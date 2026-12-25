# radio-ui

L'interface du poste en Rust doit être identique à celle du client C#. Elle ne la réécrit donc pas : elle lit les mêmes fichiers `.axaml` et reproduit la partie
d'Avalonia 11.3.22 dont ils se servent.

## Pourquoi c'est possible

- Les écrans emploient un sous-ensemble régulier d'Avalonia : une soixantaine de types, neuf extensions de balisage, des sélecteurs simples.
- Avalonia dessine avec Skia et met le texte en forme avec HarfBuzz. `skia-safe` et `harfrust` donnent les mêmes pixels, à condition de reprendre les mêmes réglages
  ([`src/text`](src/text)) et le même Skia.
- Le thème Fluent est lui-même en XAML, sous licence MIT. Ses gabarits, copiés sans changement dans [`theme/fluent`](theme/fluent), se chargent comme les écrans.

## Les étages

| Module | Rôle | État |
|---|---|---|
| `xaml` | fichier AXAML → arbre d'objets, sans interprétation | fait |
| `value` | valeurs typées, conversions depuis le texte XAML | fait |
| `registry` | types, propriétés, valeurs par défaut d'Avalonia et du poste, lus dans [`types/`](types) | fait |
| `tree` | éléments, propriétés et leurs priorités, classes, pseudo-classes, arbres logique et visuel | fait |
| `style` | ressources, sélecteurs, styles, `ControlTheme`, gabarits | fait |
| `loader` | objets XAML → éléments, styles, ressources ; liaisons gardées dans l'arbre | fait |
| `text` | polices, retour à la ligne, coupure, alignement, morceaux de styles différents | fait, sans soulignement ni surlignage |
| `layout` | mesure et placement, avec l'arrondi d'Avalonia ; listes virtualisées | fait |
| `render` | dessin avec Skia ; contrôles que le poste dessine | fait, sauf éditeur d'onde, pistes de mixage et de voix, créneaux du cadran, QR code |
| `controls`, `views` | ce qu'un contrôle d'Avalonia ou le code d'une vue calcule : gabarits, conteneurs, classes de taille | fait pour l'affichage |
| `binding` | liaisons vers les ViewModels | à faire |
| `input` | souris, clavier, focus, raccourcis, menus, glisser-déposer | à faire |
| `window` | fenêtres du système (winit), écran détaché | à faire |
| `DataGrid` | la grille de la médiathèque, un paquet à part d'Avalonia | à faire : elle occupe sa place, vide |

L'arbre appartient à un seul fil. Un élément est désigné par un identifiant dans une arène : ni compteur de références, ni cycle.

Rien n'est poussé d'un élément à l'autre : une valeur se calcule quand on la demande et se garde jusqu'au prochain changement de l'arbre. La mise en page recommence
tant qu'une valeur qu'elle a lue a changé.

`types/avalonia.txt` et `types/application.txt` viennent de `reference-ui --types`, qui les lit dans les assemblages : à refaire quand Avalonia ou un contrôle du poste
change.

## La version de Skia

`skia-safe` reste en 0.37.0, qui contient Skia m88, comme le SkiaSharp 2.88.9 du client C#. Un Skia récent calcule autrement les bords arrondis (jusqu'à 28 niveaux
d'écart) et arrondit les couleurs translucides au lieu de les tronquer. Avec la même version, tout est identique.

Reste FreeType. Sous Linux, `skia-safe` prend celle du système ; SkiaSharp contient la 2.10.4. Quelques contours de JetBrains Mono en diffèrent d'une fraction de pixel. Avec
une FreeType 2.10.4 chargée par `LD_LIBRARY_PATH`, les tests ne trouvent aucun pixel différent ; avec celle du système, les fichiers touchés ont une tolérance, écrite à côté
de sa cause dans `tests/golden.rs`. Le poste ne livre pas la 2.10.4, qui a des failles connues. Windows et macOS dessinent les glyphes eux-mêmes, pour les deux clients.

## La preuve

[`tools/reference-ui`](../../tools/reference-ui) charge un fichier AXAML avec l'application C# réelle et produit deux fichiers :

- `nom.layout` : chaque élément visuel, avec sa position et sa taille. Un élément caché n'y a que son nom : Avalonia lui laisse la place qu'il avait avant ;
- `nom.png` : l'image, une fois les transitions finies et la fenêtre entièrement redessinée.

Un test charge le même AXAML avec `radio-ui` et compare les deux. Quand un écart apparaît, la mise en page se corrige avant l'image : c'est presque toujours elle.

- `tests/golden` : de petits fichiers, un par sujet.
- `tests/screens` : toutes les vues du poste, sans ViewModel, dans une fenêtre courante, une grande, et sur un écran agrandi à 150 %.

```bash
cd rust
dotnet build tools/reference-ui -c Release
ui=$PWD/tools/reference-ui/bin/Release/net8.0/reference-ui.dll
dotnet $ui crates/radio-ui/tests/golden crates/radio-ui/tests/golden/*.axaml
dotnet $ui --screens crates/radio-ui/tests/screens/1280x720@150 1280 720 150
RADIO_UI_GOLDEN=Shell cargo test -p radio-ui --test screens -- --nocapture
```

L'image obtenue est gardée dans `target/tmp/golden`. Les textes que le code C# donne aux vues (`x:Static`) sont lus dans ses sources par le test ; à l'étage `binding`, ils
viendront des ViewModels par `Ui::set_member`.
