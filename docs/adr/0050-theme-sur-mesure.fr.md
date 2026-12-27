# ADR-0050 — Thème sur mesure du poste : un manifeste, une palette composée sur le poste, un garde-fou

[English](0050-theme-sur-mesure.md) · **Français**

**Date** : 2026-11-05 · **Statut** : accepté, révisé le 2026-12-24 (la palette se compose sur le poste, sans serveur) · **Origine** : depuis le poste, n'importe
quel utilisateur décrit en quelques mots le thème qu'il veut (« bleu nuit avec des accents orange ») ; le poste l'applique en aperçu, et le garde sous un nom
dans ses paramètres.

## Contexte
- Le poste Avalonia prend ses couleurs dans `Design/Tokens.axaml` et `Design/FluentOverrides.axaml`. Les vues les tiennent massivement par `StaticResource Brush.*`.
- Une palette composée d'après une phrase, ou relue dans un fichier de réglages, est une donnée non fiable, et un poste d'antenne ne peut pas devenir illisible.
- Un thème ne concerne que le poste : il n'a pas à dépendre du réseau, du serveur ni d'un droit.

## Décisions

### Un fichier unique : le manifeste
`Radio.Contracts/ThemeManifest.cs` décrit **tous** les éléments du thème : clé, rôle en quelques mots, valeur d'origine, groupe, nature. Trois natures :

| Nature | Quoi |
|---|---|
| `Proposed` | Ce qu'un thème choisit : les 8 fonds et filets, 4 textes, l'accent (`Cue`, `Cue.Fill`), `Info`, le focus, la sélection, le survol. **Seuls ceux-là sont enregistrés.** |
| `Derived` | Calculés (`Same`, `Mix`, `Alpha`) : fonds teintés de l'accent, variantes du bouton principal, formes d'onde, listes, barres de défilement et accents de Fluent. |
| `Fixed` | Jamais changés : ON AIR, PRÊT, AVERTISSEMENT, ERREUR, modes, natures d'éléments, vumètres, repères, tête de lecture, voile. |

Un test du poste (`ThemeManifestTests`) compare le manifeste aux deux fichiers AXAML, clé pour clé, dans l'ordre, valeur pour valeur, et vérifie à l'exécution que chaque
clé est bien un `SolidColorBrush` des ressources de l'application : le manifeste ne peut pas dériver. Ajouter un pinceau sans l'y déclarer fait échouer ce test.

### La palette est composée sur le poste
`ThemeComposer` (`src/Client/Radio.Client.Core/ClientThemes.cs`) lit les couleurs nommées dans la description : bleu, nuit, marine, cyan, turquoise, émeraude,
sapin, vert, jaune, doré, orange, rouge, bordeaux, rose, mauve, violet, gris, noir. La première donne les fonds, celle qui suit « accent » donne l'accent.
Aucune couleur reconnue : rien ne change, et le poste écrit la liste de celles qu'il comprend. Le résultat est immédiat, reproductible, et fonctionne hors ligne,
en démonstration comme relié à un serveur, quel que soit le compte.

### Le garde-fou
`Radio.Contracts/ThemeGuard.cs` juge toute palette, qu'elle vienne d'être composée ou qu'elle soit relue des réglages (le fichier peut avoir été changé à la main) :
- clés proposées seulement (une clé inconnue ou fixe est ignorée) ; couleur `#RRGGBB` ou `#AARRGGBB`, rendue opaque ; plus d'un quart des valeurs absentes ou invalides : **refus**,
  sinon valeur d'origine pour les manquantes, et c'est dit ;
- contrastes de `ThemeManifest.ContrastRules`, tous tenus par le thème d'origine (test) : AA 4,5:1 pour le texte et les couleurs d'antenne sur leurs fonds, blanc sur l'aplat de
  l'accent ; 3:1 pour le focus ; 2:1 pour le texte désactivé, hors du champ d'AA mais qui doit rester distinct ;
- correction d'abord, et elle est écrite dans l'aperçu : les fonds s'assombrissent **tous du même facteur** pour que les couches gardent leur écart, un texte illisible
  s'éclaircit, puis son fond s'assombrit. Rejouée sur son résultat, la correction ne change plus rien.
- `Repair` corrige (une proposition) ; `Validate` ne corrige rien (un thème enregistré : illisible = thème d'origine).

### Sens des couleurs d'antenne : fixes, et le rouge réservé
ON AIR, ERREUR, PRÊT, AVERTISSEMENT, les modes et les natures d'éléments sont **fixes**, à la valeur exacte du thème d'origine. Un thème qui les contiendrait
les verrait ignorées. Plutôt qu'une teinte contrôlée, plus souple mais qui aurait aussi désaccordé tous les dérivés écrits en dur (bords, fonds de boutons d'antenne), ce sont les fonds qui s'adaptent.
En plus, **le rouge est réservé** à ON AIR et aux erreurs : l'accent, la sélection et le focus quittent la bande de teinte 325°–20° (déplacés juste à côté, et dit), et un fond dans
cette bande perd sa saturation. Le reste n'est pas interdit : « accents orange » doit rester possible, et un état se lit toujours aussi par son libellé (ADR-0024).

### Le poste reste un thème sombre
Conséquence directe : ON AIR (#FF4A4A) à 4,5:1 demande des fonds de luminance 0,02 au plus. Une demande de thème clair donne sa version sombre, et le poste le dit. C'est aussi ce qui garde lisibles les
couleurs restées en dur, toutes pensées pour un fond sombre, et les clés du thème Fluent en variante sombre que le poste ne remappe pas. Le thème clair reste un autre chantier.

### Application : changer la couleur des pinceaux en place
`ThemeApplier` (poste) change `SolidColorBrush.Color` sur les instances déjà présentes dans les ressources de l'application : `StaticResource` donne la même instance, tout l'écran suit à chaud,
sans recharger ni réécrire une vue. **Vérifié par de vrais rendus Skia headless** (`ThemeApplyTests`) : écran déjà ouvert, tous les écrans, éditeurs avec formes d'onde ; aucun fond d'origine ne
reste à l'écran, et le thème d'origine rend les mêmes couleurs. Les accents de Fluent (`SystemAccentColor*`), qui sont des couleurs lues par `DynamicResource`, se remplacent dans les ressources de
l'application. Les contrôles dessinés à la main se redessinent, car ils dérivent parfois une opacité au rendu.

Six pinceaux s'ajoutent aux 72 de `Tokens.axaml` pour sortir l'accent des styles : `Cue.Line`, `Cue.Fill.Border`, `Cue.Fill.Hover`, `Cue.Fill.HoverBorder`, `Cue.Fill.Pressed`, `Info.Line` (mêmes valeurs d'origine). Les
copies de `Color.*` en pinceaux dans la médiathèque deviennent des alias des `Brush.*` (test : plus aucun `{StaticResource Color.` hors de `Tokens.axaml`).

### Au poste
- Paramètres › Apparence : description, **aperçu appliqué à tout le poste**, puis **Garder** (un nom, deux thèmes du même nom sont distingués) ou **Annuler**
  (l'état exact d'avant). Liste des thèmes : reprendre, supprimer (confirmation). Rien n'est gardé sans accord. Un thème gardé s'enregistre tout de suite, hors du brouillon des paramètres.
- `ClientConfig.ThemePresets` (les valeurs proposées seulement : le reste se recalcule, un nouveau jeton suit donc de lui-même) et `ActiveThemeId`. Sérialisation source-générée.
- Thème actif appliqué au démarrage, **avant la première fenêtre**. Disparu ou illisible : thème d'origine, et Paramètres › Apparence dit pourquoi.
- **Le retour au thème d'origine reste toujours accessible** : bouton aux couleurs écrites en dur, volontairement ; commande de la palette (Ctrl+K), depuis n'importe quel écran ; option de lancement `--theme-origine`.

## Conséquences
- Ajouter un pinceau au poste = l'ajouter au manifeste, ou le test échoue ; choisir sa nature oblige à se demander s'il doit suivre le thème.
- Ce qui reste écrit en dur ne suit pas le thème : surtout des dérivés de couleurs fixes (bords et fonds des boutons et bandeaux d'antenne, pastilles d'état), cohérents puisque ces couleurs ne changent pas ; `#CCFFFFFF` sur les boutons
  principaux, lisible parce que le garde-fou tient l'aplat de l'accent assez foncé pour du blanc ; le voile `#E00A0C0F` du dépôt de fichiers, sombre sur tous les thèmes ; les clés de Fluent non remappées, en variante sombre.
- Le serveur ne garde rien : un thème vit sur un poste, un autre poste ne le voit pas. Le partager entre postes serait un autre chantier.

## Écarté
- **Laisser un thème choisir tous les pinceaux** : bien plus de façons de se tromper, et des couleurs d'antenne qui changeraient de sens.
- **Composer la palette sur le serveur** (première version de cette décision, retirée du contrat en 1.39) : une dépendance au réseau et un droit de plus pour un
  réglage qui ne regarde que le poste.
- **Réécrire les vues en `DynamicResource`** : 600 références à changer, sans gain, puisque changer la couleur en place suffit.
