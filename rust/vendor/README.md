# Bibliothèques modifiées

`skia-bindings` 0.37.0 (licence MIT, <https://github.com/rust-skia/rust-skia>), telle que publiée sur crates.io, sauf une ligne : sa dépendance de construction
`thread_local = "~1.0.1"`, qu'elle n'utilise pas, est retirée. Elle imposait à tout le dépôt, serveur compris, une version de `thread_local` touchée par
GHSA-9hpw-r23r-xgm5 et un `tracing-subscriber` ancien.

Skia reste à la version m88 pour dessiner comme le poste C# : voir « Règles entre crates » dans `rust/README.md`.
