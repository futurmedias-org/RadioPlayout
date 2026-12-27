# radio-ui

[English](ARCHITECTURE.md) · **Français**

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
| `text` | polices, retour à la ligne, coupure, alignement, morceaux de styles différents | fait ; ni soulignement ni surlignage, dont le poste ne se sert pas |
| `layout` | mesure et placement, avec l'arrondi d'Avalonia ; listes virtualisées | fait |
| `render` | dessin avec Skia, et ce qu'il faut en refaire | fait |
| `controls`, `views` | ce qu'un contrôle d'Avalonia ou le code d'une vue calcule : gabarits, conteneurs, classes de taille, convertisseurs du poste | fait |
| `model` | ce que les ViewModels en Rust exposent aux vues : propriétés, listes, actions, horloges | fait |
| `tree/bindings` | liaisons, dans les deux sens | fait |
| `reactive` | qui a lu quoi : ne refaire que ce qui dépend d'un changement | fait |
| `input` | souris, clavier, focus, tabulation, raccourcis, touches d'accès, glisser-déposer, presse-papiers, minuteries | fait |
| `behaviour` | ce que chaque contrôle fait de ces événements : boutons, listes, menus, champs, calendrier, fenêtres surgies, barre de titre | fait |
| `data_grid` | la grille de la médiathèque, un paquet à part d'Avalonia | fait pour ce que le poste en emploie |
| `instruments` | contrôles que le poste dessine lui-même : ondes, éditeur de repères, pistes de mixage et de voix, cadrans, vumètres, QR code | fait |
| `window`, `files` | fenêtres du système (`winit`), presse-papiers, sélecteurs de fichiers | fait ; essayé sous Linux (X11), seulement compilé pour Windows et macOS |

L'arbre appartient à un seul fil. Un élément est désigné par un identifiant dans une arène : ni compteur de références, ni cycle.

## Ne refaire que ce qui change

Une valeur se calcule quand on la demande. Pendant le calcul, [`reactive`](src/reactive.rs) note ce qu'il lit : une propriété d'un élément, une classe, une place, un
`Observable` d'un ViewModel. Quand l'une de ces lectures change, le calcul est marqué, et ceux qui en dépendent sont « à vérifier » : si le résultat est le même, rien ne va
plus loin. La mesure, le placement, la composition et le dessin de chaque élément sont quatre calculs de cette sorte. Aucune propriété n'a donc à dire si elle touche la mise
en page (`AffectsMeasure`, `AffectsRender`) : cela se déduit de ce que le contrôle lit.

`Tree::layout` refait les mesures et les placements marqués, comme le `LayoutManager` d'Avalonia. `Tree::redraw` ne redessine que les rectangles touchés, sur une image gardée
d'une fois à l'autre ; `Tree::draw` redessine tout.

Un contrôle dessiné d'un bloc (une onde, une piste) se compare trait par trait : chaque trait laisse une marque ([`render/marks.rs`](src/render/marks.rs)), et seules les
marques qui changent sont redessinées. Une tête de lecture ne coûte ainsi que sa colonne de pixels.

Coût d'un changement à l'antenne, écran Antenne de 1920 × 1080, sur un cœur (`cargo bench -p radio-ui --bench frame_cost`) :

| Ce qui change | Avant (tout refaire) | Maintenant | Pixels redessinés |
|---|---|---|---|
| vumètre | 16 ms | 0,09 ms | 245 |
| grand compteur | 16 ms | 0,21 ms | 30 806 |
| tête de lecture de l'onde | 16 ms | 0,27 ms | 1 661 |
| tête de lecture de l'éditeur de repères, en plein écran | — | 0,45 ms | 71 723 |
| une valeur sans effet à l'écran | 16 ms | 1 à 6 µs | 0 |

L'horloge du poste bat à 25 Hz (40 ms). `tests/incremental.rs` change des valeurs au hasard et vérifie qu'une mise à jour partielle donne la mise en page et les pixels d'une
mise à jour complète.

## Écrire un ViewModel

[`tests/view_models.rs`](tests/view_models.rs) contient un exemple complet, et la vue qui va avec. Le passage du C# au Rust :

| C# (CommunityToolkit.Mvvm) | Rust (`radio_ui::model`) |
|---|---|
| `[ObservableProperty] private string _title;` | `title: Observable<String>` ; `title.get()`, `title.set(...)`, `title.with(\|t\| ...)` |
| `partial void OnTitleChanged(string value)` | `this.title.changed(&Rc::downgrade(&this), Self::on_title_changed)` dans `new` |
| `public string Remaining => ...` et `[NotifyPropertyChangedFor]` | une méthode, déclarée `fn remaining` dans `bindable!` ; rien à annoncer, elle suit ce qu'elle lit |
| `OnPropertyChanged(nameof(X))` pour un état ordinaire | `Trigger` : `track()` dans la lecture, `raise()` après l'écriture |
| `ObservableCollection<T>` | `ObservableList<T>` : `push`, `insert`, `remove`, `move_item`, `set`, `replace_all` |
| `[RelayCommand(CanExecute = nameof(CanPlay))]` | `Command::new(this, Self::play).when(this, Self::can_play)` |
| `[RelayCommand] async Task SaveAsync()` | `Command::future(this, Self::save)` ; occupée tant que la tâche n'a pas fini |
| `NotifyCanExecuteChanged()` | inutile si `can_play` ne lit que des `Observable` ; la méthode existe pour le reste |
| `vm.PropertyChanged += ...` | `vm.title.subscribe(...)` : l'abonnement cesse quand on lâche ce qu'il rend |
| `if (e.PropertyName is "A" or "B")` | `watch(\|\| (vm.a.get(), vm.b.get()), \|valeurs\| ...)`, une fois par tour du fil |
| `Dispatcher.UIThread.Post` | `Dispatcher::post` ; depuis un autre fil, `Dispatcher::remote()` donne de quoi poster |
| `DispatcherTimer` | `Dispatcher::every(durée, ...)`, arrêté quand on lâche la `Timer` rendue |
| `await Task.Delay` | `delay(durée).await` |
| classe de base | un champ, et `..base` dans `bindable!` |
| `record` | `bindable!(record Type { ... })` avec `#[derive(PartialEq)]` |
| `enum` | `bindable_enum!`, puis `Ui::set_enum` pour `x:Static` |

```rust
struct DeckViewModel {
    title: Observable<String>,
    is_on_air: Observable<bool>,
    play: Command,
}

bindable!(DeckViewModel: IDeck { title, is_on_air, play, fn remaining_text });

impl DeckViewModel {
    fn new() -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            title: Observable::default(),
            is_on_air: Observable::new(false),
            play: Command::new(this, Self::play_now).when(this, Self::can_play),
        })
    }

    fn can_play(&self) -> bool {
        !self.title.with(String::is_empty) && !self.is_on_air.get()
    }
}
```

- Un ViewModel vit sur le fil de l'interface, dans un `Rc`. Un autre fil n'en tient aucun : il poste ce qu'il a appris.
- Les noms Rust répondent aux noms C# que citent les vues : `is_on_air` pour `IsOnAir`. Les noms de type des gabarits (`DataType="vm:IDeck"`) sont ceux de `bindable!`.
- Une valeur égale ne prévient personne, comme `SetProperty`.
- `changed` et `subscribe` répondent tout de suite, dans l'ordre d'inscription ; une vue ne se met à jour qu'au prochain `Tree::layout`.
- Une liste garde les conteneurs des éléments qui restent. Un `Rc` se reconnaît à son identité, un `record` à son contenu.
- Une liaison n'écrit dans son ViewModel que si sa propriété le fait d'elle-même dans Avalonia (`TextBox.Text`, `IsChecked`, `SelectedItem`...) ou si `Mode` le dit.
- L'application donne à [`Ui`](src/ui.rs) ses énumérations (`set_enum`), ses autres membres statiques (`set_member`) et ses convertisseurs (`set_converter`). Ceux du client C#
  et la vue de chaque ViewModel (`ViewLocator`) sont déjà dans [`src/views/converters.rs`](src/views/converters.rs).
- Dans un test, `Dispatcher::advance(durée)` fait passer le temps sans attendre.
- Une liaison qui cite un membre inconnu n'arrête rien, comme dans Avalonia, mais elle est notée : `ui.take_binding_failures()` rend l'élément, le type et le membre. À vérifier
  dans l'essai de chaque écran : `assert!(ui.take_binding_failures().is_empty())`. Un objet absent n'est pas une faute.

## Les événements et le code des vues

`tests/input` montre chaque contrôle à l'œuvre. Pour le code d'une vue (`.axaml.cs`) :

| C# | Rust |
|---|---|
| `Click="OnAdd"` dans `CartsPage.axaml` | `ui.set_handler("CartsPage.OnAdd", \|tree, id, event\| ...)` |
| constructeur, après `InitializeComponent` | `ui.set_code("CartsPage", \|tree, id\| ...)` |
| `OnDataContextChanged`, `OnAttachedToVisualTree` | `ui.set_ready_code(...)`, juste avant la première mesure |
| `control.PointerPressed += ...` | `tree.on(id, EventKind::PointerPressed, ...)` ; `add_handler` pour la phase `Tunnel` et les événements déjà pris |
| `OnPropertyChanged`, `TextChanged`, `SelectionChanged` | `tree.on_change(id, propriété, ...)`, au tour suivant |
| `DispatcherTimer`, `Dispatcher.UIThread.Post` d'une vue | `tree.after`, `tree.every`, `tree.post` |
| `DragDrop.DoDragDrop` | `tree.start_drag(données, effets, fin)` |
| `WindowTitleBar.Attach(bar)` | `radio_ui::attach_title_bar(tree, bar)` |

- Les places dans un texte sont en octets, et non en unités UTF-16.
- Une date passe par les liaisons en texte ISO (`2026-12-25`). Le jour courant est celui du poste, ou le membre `DateTime.Today`.
- Le survol change à la souris et après un dessin : un élément qui passe sous une souris immobile est survolé au `tick` qui suit l'image.
- Les transitions du thème et de l'application avancent avec `tick` ; `Ui::set_reduced_motion` coupe celles de l'application.
- Les glisser restent dans l'application. Les fichiers venus du système entrent par `drag_entered`, `drag_over` et `dropped`.

## La fenêtre

```rust
window::run(move |windows| {
    let id = windows.open(tree, WindowOptions { position, icon, on_closing, on_placed, ..WindowOptions::default() });
})?;
```

Une fenêtre montre un arbre. La racine, une `Window`, donne le titre, la taille, les bornes et l'état ; `tree.set_window_state` l'agrandit, et la propriété suit l'opérateur
s'il le fait lui-même. `Windows` se copie dans un ViewModel : chaque demande (ouvrir, activer, fermer, `run` sur un arbre) est faite à la fin du tour. `on_closing` peut
refuser une fermeture ; `place`, `screens` et `on_placed` donnent de quoi garder et remettre la place d'une fenêtre.

- `winit` donne les fenêtres et les événements des trois systèmes. L'image est dessinée en mémoire, par le même code et avec les mêmes pixels que les essais, puis `softbuffer`
  recopie ce qui a changé : 5 µs pour un vumètre, 1,7 ms pour un écran de 1920 × 1080 entier. Aucun pilote graphique n'entre en jeu.
- Les fenêtres surgies (menus, listes, bulles) sont posées dans l'image de leur fenêtre. Elles n'en dépassent pas, alors qu'une fenêtre d'Avalonia va jusqu'au bord de l'écran :
  près du bas d'une fenêtre qui n'est pas agrandie, une liste s'ouvre vers le haut plus tôt que dans le client C#.
- Sous Windows, le cadre est celui qu'Avalonia dessine (`TitleBar`, `CaptionButtons`) ; sous macOS, les boutons du système sont sur le contenu ; sous Linux, le système garde
  son cadre, comme avec Avalonia. `WindowFrame::Drawn` force le premier, pour l'essayer partout.
- Sous Windows, le système retient la boucle tant qu'on tient la barre de titre : un fil la réveille à l'heure de chaque minuterie, et les compteurs avancent.
- Le système n'annonce pas la souris pendant un glisser de fichiers. Sa place est demandée à Windows ; ailleurs, c'est la dernière connue.
- `skia-safe` 0.37.0 n'a pas de Skia déjà compilé pour les Mac à puce Apple : il faut l'y compiler, ou livrer la version Intel.

`cargo test -p radio-ui --test window` ouvre une vraie fenêtre s'il y a un écran X (`xvfb-run -a` en donne un), y joue des gestes par le serveur, et compare l'écran à ce que
l'arbre dessine : aucun pixel différent, à 100 % et à 150 %. Sans la fonctionnalité `window`, la bibliothèque n'a besoin d'aucun système de fenêtres.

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
- `tests/session` : la fenêtre du poste avec la session de démonstration du client C# (`DemoPost`). L'outil écrit aussi ce que les vues lisent des ViewModels, et le test
  donne ces mêmes données aux mêmes liaisons, listes, gabarits et convertisseurs.
- `tests/input` : des gestes (`nom.input`) joués sur une petite vue (`nom.axaml`) par le vrai Avalonia puis par `radio-ui`. À chaque `shot`, la mise en page, les
  pseudo-classes, les curseurs de texte et l'image de chaque fenêtre sont comparés. Les commandes sont décrites en tête de
  [`Input.cs`](../../tools/reference-ui/Input.cs). Le `Tag` d'une vue y ajoute du code : une scène de glisser, une grille, un instrument.
- `tests/controls.rs`, `tests/data_grid.rs`, `tests/instruments.rs` : les essais du client C# qui ne portent que sur des contrôles.

```bash
cd rust
dotnet build tools/reference-ui -c Release
ui=$PWD/tools/reference-ui/bin/Release/net8.0/reference-ui.dll
dotnet $ui crates/radio-ui/tests/golden crates/radio-ui/tests/golden/*.axaml
dotnet $ui --screens crates/radio-ui/tests/screens/1280x720@150 1280 720 150
dotnet $ui --session crates/radio-ui/tests/session 1280 720 antenne cartoucheur piges parametres aide
dotnet $ui --input crates/radio-ui/tests/input crates/radio-ui/tests/input/*.axaml
RADIO_UI_REDUCE=1 cargo test -p radio-ui --test session   # ne garde que les membres lus
RADIO_UI_GOLDEN=Shell cargo test -p radio-ui --test screens -- --nocapture
```

L'image obtenue est gardée dans `target/tmp/golden`. Les textes que le code C# donne aux vues (`x:Static`) sont lus dans ses sources par le test ; l'application
les donnera par `Ui::set_member`.
