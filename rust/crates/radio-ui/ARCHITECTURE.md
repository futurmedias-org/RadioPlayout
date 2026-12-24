# radio-ui

L'interface du poste en Rust doit être identique à celle du client C#. Elle ne la réécrit donc pas : elle lit les mêmes fichiers `.axaml` et reproduit la partie
d'Avalonia 11.3.22 dont ils se servent.

## Pourquoi c'est possible

- Les écrans emploient un sous-ensemble régulier d'Avalonia : une soixantaine de types, neuf extensions de balisage, des sélecteurs simples.
- Avalonia dessine avec Skia et met le texte en forme avec HarfBuzz. `skia-safe` et `harfrust` donnent les mêmes pixels, à condition de reprendre les mêmes réglages
  ([`src/text.rs`](src/text.rs)). `tests/text_pixels.rs` le vérifie : aucun pixel différent.
- Le thème Fluent est lui-même en XAML, sous licence MIT. Ses gabarits se chargent comme les écrans.

## Les étages

| Module | Rôle | État |
|---|---|---|
| `xaml` | fichier AXAML → arbre d'objets, sans interprétation | fait |
| `text` | polices, mise en forme, dessin des glyphes | fait pour une ligne et une police |
| `value` | valeurs typées, conversions depuis le texte XAML | à faire |
| `tree` | éléments, propriétés et leurs priorités, classes, pseudo-classes, arbres logique et visuel | à faire |
| `style` | ressources, sélecteurs, styles, `ControlTheme`, gabarits | à faire |
| `layout` | mesure et placement, avec l'arrondi d'Avalonia | à faire |
| `render` | dessin avec Skia | à faire |
| `binding` | liaisons vers les ViewModels | à faire |
| `input` | souris, clavier, focus, raccourcis, menus, glisser-déposer | à faire |
| `window` | fenêtres du système (winit), écran détaché | à faire |

L'arbre appartient à un seul fil. Un élément est désigné par un identifiant dans une arène : ni compteur de références, ni cycle.

## La preuve

[`tools/reference-ui`](../../tools/reference-ui) charge un fichier AXAML avec l'application C# réelle et produit deux fichiers :

- `nom.layout` : chaque élément visuel, avec sa position et sa taille ;
- `nom.png` : l'image.

Un test charge le même AXAML avec `radio-ui` et compare les deux. Quand un écart apparaît, la mise en page se corrige avant l'image : c'est presque toujours elle.

```bash
cd rust/tools/reference-ui
dotnet build -c Release
dotnet bin/Release/net8.0/reference-ui.dll ../../crates/radio-ui/tests/golden ../../crates/radio-ui/tests/golden/*.axaml
```

La référence est produite sous Linux, avec la même FreeType que le test. Sous Windows et macOS, le système dessine les glyphes à sa façon, dans le client C# comme ici.
