# Le poste Avalonia : comment le code est rangé

[English](poste-avalonia.md) · **Français**

Guide pour modifier l'interface du poste. Les règles d'écran sont dans les [principes d'interface](PRINCIPES.fr.md), les jetons dans le
[système de design](design-system.fr.md).

## Deux projets

- `src/Client/Radio.Client.Presentation` : ViewModels, services d'écran, magasins de démonstration, coquille (navigation, palette, bandeaux), catalogue de
  raccourcis. Aucun framework d'interface : tout s'y teste sans fenêtre.
- `src/Client/Radio.Client.Desktop` : l'application Avalonia.

| Dossier de `Radio.Client.Desktop` | Contenu |
|---|---|
| `Composition/` | `AppHost` (injection), `AudioHost` (moteur et pilotes), `StationLauncher` (démonstration ou serveur) |
| `Platform/` | services du système : horloge d'interface, presse-papiers, fichiers, dialogues, choix du pilote audio, mise à jour |
| `Design/`, `Controls/` | système de design et contrôles |
| `Views/` | un dossier par domaine : `Shell`, `Connect`, `Antenne`, `Library`, `Editors`, `Programming`, `Airchecks`, `Settings`, `Help` |

## Principes

- **MVVM strict.** Une vue n'a que du code visuel. Toute décision est dans un ViewModel, qui expose un état (`StateTone`, `Severity`) et ne connaît ni couleur
  ni contrôle.
- **Liaisons compilées partout**, avec `x:DataType` sur chaque vue et chaque gabarit.
- **Pas de réflexion.** Les deux projets sont `IsAotCompatible` : services enregistrés à la main dans `AppHost`, vues inscrites dans `ViewLocator`, JSON généré à
  la compilation.
- **Une seule horloge.** Les compteurs suivent `IUiClock` ; pas de minuterie par contrôle.
- **Dialogues dans la fenêtre**, par `ConfirmAsync` : l'antenne reste visible et continue. Jamais de dialogue sur le chemin d'antenne.
- **Aucun secret dans le poste.** Tout ce qui compte est vérifié par le serveur.

## Ajouter un écran

1. **ViewModel** dans Presentation, dérivé de `ScreenViewModel`. `OnActivated` charge à la première visite.
2. **Vue** dans `Desktop/Views/<Domaine>/`, avec les seuls jetons et classes du système de design.
3. **Registre** : une ligne dans `ViewLocator.Views`.
4. **Navigation** : une entrée `AddNav` dans `ShellViewModel`, et ses actions dans la palette (`BuildPalette`).
5. **Touches** : les inscrire dans `ShortcutCatalog`. L'aide les affiche d'elle-même, et les tests refusent une contradiction.
6. **JSON** : tout nouveau type échangé avec le serveur s'ajoute à `ClientApiJson` (`Radio.Client.Core/ClientJson.cs`).
7. **Tests** dans `tests/Radio.Client.Desktop.Tests`. `Every_navigation_screen_has_a_registered_view` échoue si la vue manque.

## Clavier

`Views/Shell/KeyRouter.cs` reçoit chaque touche avant les contrôles et la donne au premier qui la prend : dialogue, volet de reconnexion, palette (Ctrl+K), aide
(Ctrl+F1), écran courant, champ de saisie, puis raccourcis de l'antenne. Sur un écran qui donne un autre sens aux touches (médiathèque, éditeurs), seules
les touches communes passent : FADE, STOP, modes et navigation. Espace n'y lance jamais PLAY NEXT.

Aucun geste n'est écrit en dur dans une vue : `{c:Key Ctrl+S}` pour une touche ou une infobulle, `{c:Gesture Ctrl+P}` pour un menu. Ils s'écrivent selon le système
(« Ctrl+S » sous Windows, « ⌘S » sous macOS).

## Détacher un écran

Un écran du rail peut partir dans sa propre fenêtre, sur le second écran. C'est le même ViewModel avec une vue neuve : sélection et pré-écoute continuent.
`ShellViewModel.DetachedScreens` est la vérité, `DetachedWindows` ouvre et ferme les fenêtres en la suivant. Les éditeurs (Cue, Mix, Voice track) restent dans la
fenêtre principale.

## Se reconnecter sans couper l'antenne

Quand la session expire, un bandeau propose « Se reconnecter » et l'écran de connexion s'ouvre dans un volet, sans voile : l'antenne continue et reste visible.
Voir [ADR-0016](../adr/0016-api-rest-websocket-securite.fr.md).

## Vérification contre un vrai serveur

Quelques tests jouent contre un `radio-server` lancé à part. Ils ne font rien sans `RADIO_LIVE_SERVER`. **Jamais contre un serveur d'antenne** : ils prennent
l'antenne et modifient la station.

1. Lancer un serveur sur une base SQLite jetable, avec une station et des comptes d'essai ([Développement](../developpement.fr.md#lancer-le-serveur-avec-sqlite)).
2. Donner son adresse et ses comptes : `RADIO_LIVE_SERVER`, `RADIO_LIVE_STATION`, `RADIO_LIVE_HOST`, `RADIO_LIVE_HOST_PASSWORD`, `RADIO_LIVE_OBSERVER`,
   `RADIO_LIVE_OBSERVER_PASSWORD`. Certains tests en demandent d'autres : le commentaire en tête de leur classe les cite.
3. Lancer `dotnet test tests/Radio.Client.Desktop.Tests` ou `tests/Radio.Client.Tests`.
