//! Un ViewModel comme ceux du poste, et les vues qui le suivent. `ARCHITECTURE.md` met ce fichier en regard du C#.

mod common;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use radio_ui::{
    bindable, bindable_enum,
    converters::ValueConverter,
    loader,
    model::{
        Command, Data, Dispatcher, FromValue, ListChange, Observable, ObservableList, Subscription, Timer, ToValue, Trigger, delay, watch,
    },
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    value::{Brush, Color, Size, Value},
};

bindable_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum DeckState { Idle, OnAir }
}

/// Une ligne d'heure : des donnees fixes, comparees par leur contenu (`record`).
#[derive(PartialEq)]
struct HourRow {
    label: String,
}

bindable!(record HourRow { label });

struct TrackRow {
    title: String,
    artist: Option<String>,
}

bindable!(TrackRow { title, artist });

/// Ce que tous les ecrans ont en commun, comme une classe de base en C#.
#[derive(Default)]
struct ScreenViewModel {
    note: Observable<String>,
}

bindable!(ScreenViewModel { note });

struct DeckViewModel {
    base: ScreenViewModel,
    // [ObservableProperty]
    title: Observable<String>,
    duration_ms: Observable<i64>,
    position_ms: Observable<i64>,
    is_auto: Observable<bool>,
    is_on_air: Observable<bool>,
    state: Observable<DeckState>,
    level: Observable<f64>,
    selected: Observable<Option<Rc<TrackRow>>>,
    rows: ObservableList<Data>,
    // [RelayCommand]
    play: Command,
    save: Command,
    /// Etat qui n'est pas observable.
    clicks: Cell<u32>,
    clicked: Trigger,
    journal: RefCell<Vec<String>>,
    clock: RefCell<Option<Timer>>,
}

bindable!(DeckViewModel: IDeck {
    title, position_ms, is_auto, is_on_air, state, level, selected, rows, play, save,
    fn remaining_text,
    fn click_count,
    ..base
});

impl DeckViewModel {
    fn new() -> Rc<Self> {
        let this = Rc::new_cyclic(|this| Self {
            base: ScreenViewModel::default(),
            title: Observable::default(),
            duration_ms: Observable::new(180_000),
            position_ms: Observable::new(0),
            is_auto: Observable::new(true),
            is_on_air: Observable::new(false),
            state: Observable::new(DeckState::Idle),
            level: Observable::new(-6.0),
            selected: Observable::default(),
            rows: ObservableList::new(),
            play: Command::new(this, Self::play_now).when(this, Self::can_play),
            save: Command::future(this, Self::save_now),
            clicks: Cell::new(0),
            clicked: Trigger::default(),
            journal: RefCell::default(),
            clock: RefCell::default(),
        });
        // partial void OnTitleChanged(string value)
        this.title.changed(&Rc::downgrade(&this), Self::on_title_changed);
        this
    }

    fn on_title_changed(&self, title: &String) {
        self.journal.borrow_mut().push(format!("titre {title}"));
    }

    /// Une propriete calculee n'annonce rien : elle suit ce qu'elle lit.
    fn remaining_text(&self) -> String {
        let seconds = (self.duration_ms.get() - self.position_ms.get()) / 1000;
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }

    fn click_count(&self) -> u32 {
        self.clicked.track();
        self.clicks.get()
    }

    fn can_play(&self) -> bool {
        !self.title.with(String::is_empty) && !self.is_on_air.get()
    }

    fn play_now(&self) {
        self.is_on_air.set(true);
        self.state.set(DeckState::OnAir);
        self.clicks.set(self.clicks.get() + 1);
        self.clicked.raise();
    }

    async fn save_now(self: Rc<Self>) {
        delay(Duration::from_millis(300)).await;
        self.journal.borrow_mut().push("enregistre".to_owned());
    }

    fn start_clock(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        let tick = move || {
            if let Some(this) = this.upgrade() {
                this.position_ms.set(this.position_ms.get() + 40);
            }
        };
        self.clock.replace(Some(Dispatcher::every(Duration::from_millis(40), tick)));
    }
}

fn track(title: &str, artist: Option<&str>) -> Rc<TrackRow> {
    Rc::new(TrackRow {
        title: title.to_owned(),
        artist: artist.map(str::to_owned),
    })
}

struct Screen {
    tree: Tree,
    view: ElementId,
    deck: Rc<DeckViewModel>,
}

const SIZE: Size = Size::new(400.0, 700.0);

impl Screen {
    fn open() -> Self {
        let ui = common::application_with("Exemple", "tests/models");
        ui.set_enum("DeckState", DeckState::ALL.iter().map(ToValue::to_value));
        ui.set_converter(
            "Converters.StateBrush",
            ValueConverter::new(|_, state, _| {
                let color = match DeckState::from_value(state)? {
                    DeckState::Idle => 0xff00_0000,
                    DeckState::OnAir => 0xffff_0000,
                };
                Some(Value::Brush(Brush::new(Color::from_argb(color))))
            }),
        );
        let decibels = ValueConverter::new(|_, level, _| Some(Value::text(&format!("{} dB", level.as_double()?))))
            .with_back(|_, text, _| text.as_text()?.trim_end_matches(" dB").parse().ok().map(Value::Double));
        ui.set_converter("Converters.Decibels", decibels);
        let mut tree = Tree::new(ui.clone());
        let view = loader::load_view(&mut tree, "avares://Exemple/conducteur.axaml").unwrap_or_else(|error| panic!("{error}"));
        let deck = DeckViewModel::new();
        common::host(&mut tree, view, SIZE);
        tree.set_value(view, p::DATA_CONTEXT, Source::Value(deck.to_value()));
        let mut screen = Self { tree, view, deck };
        screen.update();
        assert!(ui.take_errors().is_empty());
        screen
    }

    fn update(&mut self) {
        self.tree.layout(SIZE);
        // Un tour complet : les champs suivent leur texte une fois places.
        self.tree.tick(Dispatcher::now());
    }

    fn named(&self, name: &str) -> ElementId {
        self.tree
            .find_name(self.view, name)
            .unwrap_or_else(|| panic!("« {name} » introuvable"))
    }

    fn text(&self, name: &str) -> String {
        self.tree.value(self.named(name), p::TEXT).display()
    }

    fn is_enabled(&self, name: &str) -> bool {
        !self.tree.has_class(self.named(name), ":disabled")
    }

    /// Textes visibles sous un element, dans l'ordre.
    fn texts(&self, name: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut pending = vec![self.named(name)];
        while let Some(id) = pending.pop() {
            if self.tree.is_a(id, t::TEXT_BLOCK) {
                found.push(self.tree.value(id, p::TEXT).display());
            }
            pending.extend(self.tree.element(id).visual_children.iter().rev());
        }
        found
    }

    fn containers(&self, name: &str) -> Vec<ElementId> {
        let mut containers = self.tree.element(self.named(name)).logical_children.clone();
        containers.retain(|id| self.tree.element(*id).item_index.is_some());
        containers.sort_by_key(|id| self.tree.element(*id).item_index);
        containers
    }
}

#[test]
fn views_follow_properties_and_computed_ones() {
    let mut screen = Screen::open();
    assert_eq!(screen.text("Remaining"), "3:00");
    screen.deck.title.set("Le direct");
    screen.deck.position_ms.set(61_000);
    screen.update();
    assert_eq!(
        (screen.text("Title"), screen.text("Remaining")),
        ("Le direct".to_owned(), "1:59".to_owned())
    );
    assert_eq!(*screen.deck.journal.borrow(), ["titre Le direct"]);
    // Une valeur egale ne previent personne.
    assert!(!screen.deck.title.set("Le direct"));
    assert!(!screen.tree.needs_update());
}

#[test]
fn an_unread_property_costs_nothing() {
    let mut screen = Screen::open();
    screen.deck.clicked.raise();
    assert!(!screen.tree.needs_update());
}

#[test]
fn edits_go_back_to_the_view_model() {
    let mut screen = Screen::open();
    let set = |screen: &mut Screen, name: &str, property, value| {
        let id = screen.named(name);
        screen.tree.set_current(id, property, value);
    };
    set(&mut screen, "Title", p::TEXT, Value::text("Soirée"));
    assert_eq!(screen.deck.title.get(), "Soirée");
    set(&mut screen, "Manual", p::IS_CHECKED, Value::Bool(true));
    assert!(!screen.deck.is_auto.get());
    assert_eq!(screen.tree.value(screen.named("Auto"), p::IS_CHECKED), Value::Bool(false));
    set(&mut screen, "Level", p::TEXT, Value::text("-12 dB"));
    assert_eq!(screen.deck.level.get(), -12.0);
    // Un texte que le convertisseur refuse reste affiche, sans toucher au ViewModel, jusqu'au prochain changement de celui-ci.
    set(&mut screen, "Level", p::TEXT, Value::text("fort"));
    assert_eq!((screen.deck.level.get(), screen.text("Level")), (-12.0, "fort".to_owned()));
    screen.deck.level.set(-3.0);
    assert_eq!(screen.text("Level"), "-3 dB");
}

#[test]
fn an_explicit_binding_waits_to_be_asked() {
    let mut screen = Screen::open();
    let note = screen.named("Note");
    screen.tree.set_current(note, p::TEXT, Value::text("À vérifier"));
    assert_eq!(screen.deck.base.note.get(), "");
    assert_eq!(screen.text("Note"), "À vérifier");
    screen.tree.update_source(note, p::TEXT);
    assert_eq!(screen.deck.base.note.get(), "À vérifier");
}

#[test]
fn missing_and_null_values_have_their_replacement() {
    let mut screen = Screen::open();
    assert_eq!(screen.text("Artist"), "Aucun titre choisi");
    let selected = track("Intro", Some("Clara"));
    screen.deck.selected.set(selected.clone());
    screen
        .deck
        .rows
        .push(track("Sans auteur", None).to_value().as_data().unwrap().clone());
    screen.update();
    assert_eq!(screen.text("Artist"), "Clara");
    assert_eq!(screen.texts("Rows"), ["Sans auteur", "Artiste inconnu"]);
}

#[test]
fn a_selection_outside_the_list_is_given_back_empty() {
    let mut screen = Screen::open();
    // Rien n'etait choisi : la liste n'a rien a annoncer.
    screen.deck.selected.set(track("Ailleurs", None));
    screen.update();
    assert!(screen.deck.selected.get().is_some());
    let row = track("Intro", None);
    screen.deck.rows.push(row.to_value().as_data().unwrap().clone());
    screen.deck.selected.set(row);
    screen.update();
    assert!(screen.deck.selected.get().is_some());
    // Un titre etait choisi, et ne l'est plus.
    screen.deck.selected.set(track("Ailleurs", None));
    screen.update();
    assert!(screen.deck.selected.get().is_none());
}

#[test]
fn converters_read_enumerations() {
    let mut screen = Screen::open();
    let brush = |screen: &Screen| screen.tree.value(screen.named("State"), p::BACKGROUND).as_brush().unwrap().color();
    assert_eq!(brush(&screen), Color::from_argb(0xff00_0000));
    assert!(!screen.tree.is_visible(screen.named("IsLive")));
    screen.deck.state.set(DeckState::OnAir);
    screen.update();
    assert_eq!(brush(&screen), Color::from_argb(0xffff_0000));
    assert!(screen.tree.is_visible(screen.named("IsLive")));
}

#[test]
fn buttons_follow_their_command() {
    let screen = Screen::open();
    assert!(!screen.is_enabled("Play"), "sans titre, rien a lancer");
    assert!(!screen.is_enabled("Missing"), "une commande introuvable grise son bouton");
    screen.deck.title.set("Le direct");
    assert!(screen.is_enabled("Play"));
    assert!(screen.deck.play.execute(&Value::Null));
    assert!(!screen.is_enabled("Play") && !screen.is_enabled("Auto"));
    assert!(!screen.deck.play.execute(&Value::Null));
    assert_eq!(screen.deck.click_count(), 1);
}

#[test]
fn an_asynchronous_command_is_busy_until_it_ends() {
    let screen = Screen::open();
    screen.deck.save.execute(&Value::Null);
    assert!(screen.deck.save.is_running() && !screen.is_enabled("Save"));
    Dispatcher::advance(Duration::from_millis(299));
    assert!(screen.deck.journal.borrow().is_empty());
    Dispatcher::advance(Duration::from_millis(1));
    assert_eq!(*screen.deck.journal.borrow(), ["enregistre"]);
    assert!(screen.is_enabled("Save"));
}

#[test]
fn lists_keep_the_containers_of_what_stays() {
    let mut screen = Screen::open();
    let rows = [track("A", None), track("B", None), track("C", None)];
    screen.deck.rows.push(Data::new(Rc::new(HourRow { label: "8 h".to_owned() })));
    screen.deck.rows.extend(rows.iter().cloned().map(Data::new));
    screen.update();
    for name in ["Rows", "List"] {
        assert_eq!(screen.texts(name)[..3], ["Heure 8 h", "A", "Artiste inconnu"], "{name}");
        let before = screen.containers(name);
        assert_eq!(before.len(), 4);
        let deck = screen.deck.clone();
        let changed = |screen: &mut Screen, expected: [Option<usize>; 4], what: &str| {
            screen.update();
            let after = screen.containers(name);
            let same: Vec<Option<usize>> = after.iter().map(|id| before.iter().position(|old| old == id)).collect();
            assert_eq!(
                same,
                expected.iter().copied().take(same.len()).collect::<Vec<_>>(),
                "{name}, {what}"
            );
        };
        deck.rows.move_item(3, 1);
        changed(&mut screen, [Some(0), Some(3), Some(1), Some(2)], "deplacement");
        deck.rows.move_item(1, 3);
        let last = deck.rows.remove(3).unwrap();
        changed(&mut screen, [Some(0), Some(1), Some(2), None], "retrait");
        deck.rows.insert(1, last);
        changed(&mut screen, [Some(0), None, Some(1), Some(2)], "ajout");
        deck.rows.move_item(1, 3);
        screen.update();
    }
}

#[test]
fn a_selection_goes_through_the_view_model() {
    let mut screen = Screen::open();
    let rows = [track("A", None), track("B", Some("Clara"))];
    screen.deck.rows.extend(rows.iter().cloned().map(Data::new));
    screen.deck.selected.set(rows[1].clone());
    screen.update();
    let containers = screen.containers("List");
    assert!(screen.tree.has_class(containers[1], ":selected") && !screen.tree.has_class(containers[0], ":selected"));
    let list = screen.named("List");
    screen.tree.set_current(list, p::SELECTED_ITEM, rows[0].to_value());
    assert!(screen.deck.selected.get().is_some_and(|row| Rc::ptr_eq(&row, &rows[0])));
}

#[test]
fn a_clock_runs_on_the_dispatcher() {
    let mut screen = Screen::open();
    screen.deck.start_clock();
    Dispatcher::advance(Duration::from_secs(10));
    screen.update();
    assert_eq!(screen.text("Remaining"), "2:50");
    screen.deck.clock.take();
    Dispatcher::advance(Duration::from_secs(10));
    assert_eq!(screen.deck.position_ms.get(), 10_000);
}

#[test]
fn a_background_task_posts_to_the_view_model() {
    let screen = Screen::open();
    let remote = Dispatcher::remote();
    let title = std::thread::spawn(|| "Depuis le reseau".to_owned()).join().unwrap();
    thread_local!(static DECK: RefCell<Option<Rc<DeckViewModel>>> = const { RefCell::new(None) });
    DECK.set(Some(screen.deck.clone()));
    // Seul le texte passe d'un fil a l'autre ; le ViewModel est repris sur le sien.
    std::thread::spawn(move || {
        remote.post(move || DECK.with_borrow(|deck| assert!(deck.as_ref().unwrap().title.set(title))));
    })
    .join()
    .unwrap();
    assert_eq!(screen.deck.title.get(), "");
    Dispatcher::advance(Duration::ZERO);
    assert_eq!(screen.deck.title.get(), "Depuis le reseau");
}

#[test]
fn subscriptions_end_with_their_owner() {
    let deck = DeckViewModel::new();
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let titles: Subscription = deck.title.subscribe({
        let seen = seen.clone();
        move |title| seen.borrow_mut().push(title.clone())
    });
    let changes = deck.rows.subscribe({
        let seen = seen.clone();
        move |change: &ListChange| seen.borrow_mut().push(format!("{change:?}"))
    });
    let remaining = watch(
        {
            let deck = deck.clone();
            move || deck.remaining_text()
        },
        {
            let seen = seen.clone();
            move |text| seen.borrow_mut().push(text.clone())
        },
    );
    deck.title.set("Un");
    deck.rows.push(Data::new(track("A", None)));
    deck.position_ms.set(500);
    deck.position_ms.set(60_000);
    Dispatcher::advance(Duration::ZERO);
    assert_eq!(*seen.borrow(), ["Un", "Inserted { index: 0, count: 1 }", "2:00"]);
    drop((titles, changes, remaining));
    deck.title.set("Deux");
    deck.position_ms.set(120_000);
    deck.rows.clear();
    Dispatcher::advance(Duration::ZERO);
    assert_eq!(seen.borrow().len(), 3);
}

#[test]
fn a_binding_to_an_unknown_member_is_reported() {
    let content = r##"<StackPanel DataContext="{Binding}">
          <TextBlock x:Name="Juste" Text="{Binding Title}"/>
          <TextBlock x:Name="Faute" Text="{Binding Titel, FallbackValue='?'}"/>
          <TextBlock x:Name="Absent" Text="{Binding Artist.Length}"/>
          <TextBlock x:Name="Element" Text="{Binding #Juste.Texte}"/>
        </StackPanel>"##;
    let mut tree = common::open_text(Size::new(200.0, 100.0), content, |_| {});
    let root = tree.root().unwrap();
    // Sans ViewModel, rien n'est encore une faute de sa part.
    let failures = |tree: &Tree| -> Vec<String> { tree.ui().take_binding_failures().iter().map(ToString::to_string).collect() };
    assert_eq!(failures(&tree), ["TextBlock.Text : TextBlock n'a pas de membre Texte"]);
    tree.set_value(root, p::DATA_CONTEXT, Source::Value(Value::Data(Data::new(track("Aube", None)))));
    tree.advance(Duration::ZERO);
    assert_eq!(failures(&tree), ["TextBlock.Text : TrackRow n'a pas de membre Titel"]);
}

/// Une action encore en cours a la fermeture : la lacher previent son bouton, ce qui n'est plus possible pendant la destruction des donnees du fil.
#[test]
fn work_in_progress_is_dropped_before_the_thread_ends() {
    struct Endless;
    std::thread::spawn(|| {
        let target = Rc::new(Endless);
        let command = Command::future(&Rc::downgrade(&target), |_: Rc<Endless>| std::future::pending());
        let running = Rc::new(command);
        let seen = running.clone();
        let _watch = watch(move || seen.is_running(), |_| {});
        running.execute(&Value::Null);
        Dispatcher::run(Duration::from_millis(1));
        assert!(running.is_running());
        Dispatcher::clear();
        assert!(!running.is_running());
        assert_eq!(Dispatcher::run(Duration::from_millis(2)), None);
    })
    .join()
    .unwrap();
}
