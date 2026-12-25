# Bibliothèques modifiées

`skia-bindings` 0.37.0 (licence MIT, <https://github.com/rust-skia/rust-skia>), telle que publiée sur crates.io, sauf une ligne : sa dépendance de construction
`thread_local = "~1.0.1"`, qu'elle n'utilise pas, est retirée. Elle imposait à tout le dépôt, serveur compris, une version de `thread_local` touchée par
GHSA-9hpw-r23r-xgm5 et un `tracing-subscriber` ancien.

Skia reste à la version m88 pour dessiner comme le poste C# : voir « Règles entre crates » dans `rust/README.md`.

`velopack` 1.2.158 (licence MIT, <https://github.com/velopack/velopack>), telle que publiée sur crates.io, sans ses tests, avec `zip` 9 au lieu de 8.6 (trois lignes de
`src/bundle.rs` adaptées) : les versions
d'avant sont touchées par GHSA-m665-v7pm-7grj, GHSA-q7v9-x93c-xqv3, GHSA-hjqx-j4rw-g7xv et GHSA-9hj8-73fh-9963. À retirer dès qu'une version stable de velopack l'utilise.
