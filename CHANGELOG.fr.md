# Journal des versions

[English](CHANGELOG.md) · **Français**

Le format suit [Keep a Changelog](https://keepachangelog.com/fr/1.1.0/) et les numéros [SemVer](https://semver.org/lang/fr/). Le serveur, le poste, l'image et le chart
portent le même numéro.

## [Non publié]

### Ajouté

- Le serveur et le poste réécrits en Rust, dans [`rust/`](rust/README.fr.md), à côté de la version C#. Mêmes écrans, mêmes réglages, même base et mêmes échanges : un poste
  C# parle au serveur Rust, et inversement. Pas encore publiés : à essayer depuis les sources, après une sauvegarde de la base.
- Les installateurs Windows et macOS (puces Apple) du poste Rust, essayés par la CI ; ils mettent à jour un poste C# déjà installé.
- Une image Docker du serveur Rust (`rust/Dockerfile`), qui s'utilise à la place de l'image actuelle.
- Un workflow, **Rust packages**, qui construit ces paquets en version d'essai (0.7.0-rc.1), sans les publier.

### Modifié

- La CI ne vérifie plus que la version Rust ; la version C# n'évolue plus.
- La documentation est en anglais, avec une version française de chaque page (`page.fr.md`).

### Modifié (version Rust seulement)

- Les changements décidés listés dans [`rust/README.md`](rust/README.fr.md#changements-décidés).

### Corrigé (version Rust seulement)

- Les défauts de la version C# listés dans [`rust/README.md`](rust/README.fr.md) ; la version C# ne les corrigera pas.

## [0.6.0] - 2026-12-24

Première version libre. Le serveur et le poste, développés jusqu'ici dans deux dépôts privés, sont réunis dans celui-ci.

### Ajouté

- Une seule solution, `RadioPlayout.sln`, qui se construit sous Linux, Windows et macOS.
- Vérification des pull requests : construction sur les trois systèmes, toutes les suites de tests avec une vraie MariaDB, chart, image, scripts, liens et secrets.
- Publication sur un tag : image et chart dans `ghcr.io`, poste Windows et macOS avec leur flux de mise à jour.

### Modifié

- Un thème sur mesure se compose sur le poste, à partir de la description, sans service extérieur.

### Retiré

- L'assistant, ses suggestions de titres et son agent de programmation. La migration `RemoveAssistant` supprime leurs tables : sauvegarder la base avant la mise à jour si
  leur contenu compte.
- L'ancien client Windows, remplacé par le poste. L'édition avancée du cartoucheur (libellé, couleur, grille, pages) n'a pas encore d'équivalent.

[Non publié]: https://github.com/futurmedias-org/RadioPlayout/compare/v0.6.0...HEAD
[0.6.0]: https://github.com/futurmedias-org/RadioPlayout/releases/tag/v0.6.0
