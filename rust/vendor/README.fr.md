# Bibliothèques modifiées

[English](README.md) · **Français**

`skia-bindings` 0.37.0 (licence MIT, <https://github.com/rust-skia/rust-skia>), telle que publiée sur crates.io, sauf deux dépendances de construction. Sa dépendance de construction
`thread_local = "~1.0.1"`, qu'elle n'utilise pas, est retirée. Elle imposait à tout le dépôt, serveur compris, une version de `thread_local` touchée par
GHSA-9hpw-r23r-xgm5 et un `tracing-subscriber` ancien. `ureq`, qui télécharge Skia pendant la construction, passe de la version 1 à la version 3 (quelques lignes de
`build_support/utils.rs`) : l'ancienne amenait `webpki` 0.21, touché par GHSA-8qv2-5vq6-g2g7.

Deux ajouts pour les Mac à puce Apple, pour lesquels Skia m88 n'a jamais été publiée toute prête : elle se compile depuis ses sources avec un compilateur actuel et
Python 3 (il faut une commande `python` et Xcode ; quelques minutes, la première fois), et reprend l'interface publiée pour les Mac Intel, que `bindgen` 0.56 ne sait plus
générer. L'interface va dans le dossier de construction, et non plus dans `src/`.

`build_support/skia.rs` corrige aussi, dans les sources de Skia téléchargées, `gn/find_xcode_sysroot.py` : sous Python 3, il rend un chemin inutilisable. Il corrige
de même `zutil.h` (zlib) et `pngpriv.h` (libpng), qui prennent un macOS actuel pour Mac OS 9. Sans cela, la construction pour les puces Apple échoue. Skia reste à la version m88 pour dessiner comme le poste C# : voir « Règles entre crates » dans `rust/README.md`.

`velopack` 1.2.158 (licence MIT, <https://github.com/velopack/velopack>), telle que publiée sur crates.io, sans ses tests, avec `zip` 9 au lieu de 8.6 (trois lignes de
`src/bundle.rs` adaptées) : les versions
d'avant sont touchées par GHSA-m665-v7pm-7grj, GHSA-q7v9-x93c-xqv3, GHSA-hjqx-j4rw-g7xv et GHSA-9hj8-73fh-9963. À retirer dès qu'une version stable de velopack l'utilise.
