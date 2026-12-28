# Contribuer à Radio Playout

[English](CONTRIBUTING.md) · **Français**

Merci de votre aide. Un bug bien décrit, une page de documentation corrigée ou un retour d'antenne comptent autant que du code. Les échanges se font en français ou en
anglais, dans le respect du [code de conduite](CODE_OF_CONDUCT.fr.md).

## Signaler un bug, proposer une idée

Chercher d'abord dans les [issues existantes](https://github.com/futurmedias-org/RadioPlayout/issues), puis en ouvrir une : le formulaire demande ce qu'il faut. Retirer des
journaux joints les mots de passe, les adresses et les noms de personnes. Une faille de sécurité ne va jamais dans une issue : voir [SECURITY.md](SECURITY.fr.md).

## Proposer un changement

Pour une correction simple, ouvrir directement une pull request. Pour une nouveauté ou un changement de comportement, ouvrir d'abord une issue : cela évite d'écrire un code
qui ne pourra pas être repris.

Le code à modifier est la version Rust, dans [`rust/`](rust/README.fr.md). La version C# (`src/`, `tests/`) n'évolue plus et la CI ne la vérifie plus.

1. Créer un fork, puis une branche depuis `main`.
2. Préparer sa machine et lancer le projet : [Développement](docs/developpement.fr.md).
3. Faire un changement par pull request, avec les tests qui le prouvent.
4. Vérifier avant d'envoyer :

   ```bash
   cd rust
   cargo fmt --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test -p <la crate touchée>
   ```

5. Ouvrir la pull request vers `main`, avec un titre en anglais selon la convention ci-dessous.

### Titre des pull requests

En anglais, au format [Conventional Commits](https://www.conventionalcommits.org/) : `type(scope): summary`. Le titre devient le message du commit sur `main`.

- **type** : `feat` (nouveauté), `fix` (correction), `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `chore`. Un `!` avant les deux-points annonce un changement
  incompatible : `feat(api)!: …`.
- **scope**, facultatif : `client`, `server`, `audio`, `api`, `db`, `rust`, `deploy`, `deps`.
- **summary** : l'effet, à l'impératif, sans majuscule ni point final.

| Exemple | |
|---|---|
| `fix(client): keep the playlist position after a reconnection` | correction du poste |
| `feat(server): export airchecks to S3` | nouveauté du serveur |
| `ci: build the Rust packages on every pull request` | vérifications |

Les branches suivent le même vocabulaire : `fix/playlist-position`. Les noms des workflows, des jobs et des étapes de la CI sont aussi en anglais.

La CI construit et teste ce que votre changement concerne. Le contrôle **CI** doit être vert et un mainteneur doit relire avant la fusion. Les
commits d'une pull request sont fusionnés en un seul.

## Ce qui est attendu du code

Les conventions sont dans [Développement](docs/developpement.fr.md#conventions). Les règles qui comptent le plus :

- **L'antenne ne s'arrête jamais.** Une erreur se journalise et se contourne ; elle ne remonte pas jusqu'au son. Rien n'alloue, ne verrouille ni ne lit un fichier dans le
  thread audio.
- **Les anciens postes continuent de marcher.** Le contrat de l'API ne change que par ajouts ; une migration publiée ne se modifie plus.
- **Le produit est générique.** Aucun nom de station, de personne, d'adresse ou de serveur réel, y compris dans les tests.
- **Aucun secret dans le dépôt.** La CI le vérifie.
- **Une décision qui engage la suite** s'écrit dans un [ADR](docs/adr/README.fr.md).
- **Une nouvelle dépendance** se justifie dans la pull request, a une licence compatible avec l'AGPL-3.0 et s'ajoute à [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.fr.md).

Un changement visible par l'utilisateur s'ajoute à la section « Non publié » du [journal des versions](CHANGELOG.fr.md), dans les deux langues.

**La documentation** est écrite en anglais (`page.md`), avec une version française à côté (`page.fr.md`). Mettre à jour les deux ; si vous ne connaissez qu'une des deux langues,
dites-le dans la pull request et un mainteneur complétera l'autre.

## Licence des contributions

En proposant un changement, vous acceptez qu'il soit publié sous la [licence du projet](LICENSE), AGPL-3.0 ou ultérieure, et vous affirmez avoir le droit de le faire. Vous
gardez vos droits d'auteur ; il n'y a pas d'accord à signer.
