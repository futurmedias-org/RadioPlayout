# Radio Playout en Rust

Réécriture du serveur et du poste en Rust, sur la branche `rust`. La version C# de `src/` reste la référence : le portage reprend son comportement, il ne le change pas.

## Règles

- **Même contrat.** Mêmes routes, même JSON, même base de données, mêmes variables d'environnement, mêmes commandes. Un poste C# parle au serveur Rust, et inversement.
- **Même poste, au pixel près.** Le client Rust lit les fichiers `.axaml` de `src/Client/Radio.Client.Desktop` et les dessine avec Skia, comme Avalonia. Un écran ne se
  réécrit pas : il se charge. Les captures du client C# servent de référence.
- **Mêmes tests.** Chaque test C# est porté avec le même nom, en `snake_case`. Une brique est finie quand tous les siens passent. Un test écarté est noté ici avec sa raison.
- **Une crate par projet C#**, et un module par fichier : on retrouve le code d'origine sans chercher.
- Noms en anglais, commentaires et messages en français, comme dans le C#. Les commentaires qui expliquent une règle sont repris.
- Pas d'`unsafe` hors des appels au système et du chemin temps réel, et toujours avec un commentaire `SAFETY`.
- Le chemin temps réel de `radio-audio` n'alloue pas, ne verrouille pas et ne fait pas d'entrée-sortie.

## Avancement

| Crate | Projet C# | État |
|---|---|---|
| `radio-contracts` | `Radio.Contracts` | en cours |
| `radio-audio` | `Radio.Audio` | en cours |
| `radio-ui` | Avalonia (la partie utilisée par le poste) | en cours : [architecture](crates/radio-ui/ARCHITECTURE.md) |
| `radio-automation` | `Radio.Automation` | à faire |
| `radio-server-*` | `Radio.Server.Data`, `Encoders`, `Core`, `Api`, `Host` | à faire |
| `radio-client-*` | `Radio.Client.Core`, `NativeAudio`, `Audio`, `Presentation`, `Desktop` | à faire |

## Vérifier

```bash
cd rust
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
