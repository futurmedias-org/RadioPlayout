//! Chaque liaison des vues du poste trouve son membre dans les vrais ViewModels, du bon genre, et qui s'ecrit quand la vue l'ecrit.
//!
//! `radio-ui` ne signale pas une liaison qui ne trouve rien : elle est peut-etre seulement nulle. Les fichiers sont donc relus ici, et chaque chemin suivi depuis
//! des ViewModels vivants, montres dans tous leurs etats. Un ecran qui arrive ajoute son dossier a [`VIEWS`] et ses etats a [`samples`].

use std::{collections::BTreeSet, fmt::Write, path::Path, rc::Rc};

use radio_automation::remote::ConsoleSignature;
use radio_client_presentation::{
    airchecks::AircheckScreenViewModel,
    editors::{CueEditorScreenViewModel, MixEditorScreenViewModel, VoiceTrackScreenViewModel},
    help::HelpScreenViewModel,
    library::MediaLibraryScreenViewModel,
    programming::{CampaignPageViewModel, GridPageViewModel, ProgrammingScreenViewModel, ProgrammingTab},
    services::{ConfirmRequest, DialogService as _},
    session::demo_media,
    settings::{PosteSettingsOptions, PosteSettingsScreenViewModel},
    shell::{AntennaSwitcherViewModel, ComingSoonScreenViewModel, DetachedScreenViewModel, Severity, ToastShow as _},
    static_members,
    view_models::{
        CategoryTreePickerViewModel, ClockEditorViewModel, ConnectOptions, ConnectViewModel, ItemStatus, RulesEditorViewModel,
        SequenceEditorViewModel, StationItem, console_settings_view_model,
    },
};
use radio_contracts::{MediaCategoryMembershipRequest, station_hosting_states};
use radio_ui::{
    model::{Data, ToValue as _},
    value::Value,
};
use roxmltree::{Document, Node};

use super::{
    harness::{DemoPost, LiveOptions, PostOptions, station, wait, wait_until},
    screens, updates, views,
};

const VIEWS: [&str; 30] = [
    "Views/Shell/MainWindow.axaml",
    "Views/Shell/ShellView.axaml",
    "Views/Shell/DetachedScreenWindow.axaml",
    "Views/Shell/DialogLayer.axaml",
    "Views/Shell/ToastLayer.axaml",
    "Views/Shell/ShellStyles.axaml",
    "Views/Connect/ConnectView.axaml",
    "Views/Screens/ComingSoonScreenView.axaml",
    "Views/Antenne",
    "Views/Airchecks",
    "Views/Editors/CueEditorScreenView.axaml",
    "Views/Editors/EditorKeysPanel.axaml",
    "Views/Editors/MixEditorScreenView.axaml",
    "Views/Editors/VoiceTrackScreenView.axaml",
    "Views/Help",
    "Views/Library",
    "Views/Programming/CategoryTreePicker.axaml",
    "Views/Programming/ClocksPage.axaml",
    "Views/Programming/GridPage.axaml",
    "Views/Programming/SequencesPage.axaml",
    "Views/Programming/RulesPage.axaml",
    "Views/Programming/CampaignsPage.axaml",
    "Views/Programming/ProgrammingScreenView.axaml",
    "Views/Programming/ProgrammingStyles.axaml",
    "Views/Programming/LogPage.axaml",
    "Views/Programming/LogAddPickerView.axaml",
    "Views/Programming/GenerateDialog.axaml",
    "Views/Programming/VoiceTrackPage.axaml",
    "Views/Settings",
    "Controls",
];

const XAML: &str = "http://schemas.microsoft.com/winfx/2006/xaml";

/// Une liaison d'une vue : le chemin se lit depuis un objet de la classe `scope`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Binding {
    scope: String,
    path: String,
    /// Propriete qui la recoit, et ce que son genre demande.
    property: String,
    kind: Option<Kind>,
    written: bool,
    place: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Bool,
    List,
    Command,
}

impl Kind {
    fn accepts(self, value: &Value) -> bool {
        match (self, value) {
            (_, Value::Null) | (Self::Bool, Value::Bool(_)) | (Self::List, Value::List(_)) => true,
            (Self::Command, Value::Data(data)) => data.can_execute(&Value::Null).is_some(),
            _ => false,
        }
    }
}

fn class_name(name: &str) -> String {
    let name = name.trim().trim_start_matches("{x:Type").trim_end_matches('}').trim();
    name.rsplit(':').next().unwrap_or(name).to_owned()
}

/// Lit `{Binding …}` : le chemin, et s'il porte un convertisseur ou un format.
fn read_binding(text: &str) -> Option<(String, bool, bool)> {
    let inner = text.trim().strip_prefix("{Binding")?.trim_end().strip_suffix('}')?;
    if !inner.is_empty() && !inner.starts_with([' ', '\n', '\r']) {
        return None;
    }
    let mut path = String::new();
    let (mut converted, mut one_way) = (false, false);
    for (index, part) in inner.split(',').enumerate() {
        let part = part.trim();
        match part.split_once('=') {
            Some(("Path", value)) => value.trim().clone_into(&mut path),
            Some(("Converter" | "StringFormat", _)) => converted = true,
            Some(("Mode", mode)) => one_way = mode.trim() != "TwoWay",
            Some(_) => {}
            None if index == 0 => part.clone_into(&mut path),
            None => {}
        }
    }
    Some((path, converted, one_way))
}

/// Suit `prefixe` (donne par un `DataContext` lie) et le chemin, en changeant de classe sur `((vm:Classe)DataContext)`.
fn locate(scope: &(String, String), path: &str) -> Option<(String, String)> {
    let path = path.trim().trim_start_matches('!');
    if let Some((_, rest)) = path.split_once("((") {
        let (class, rest) = rest.split_once(')')?;
        return Some((class_name(class), rest.trim_start_matches("DataContext).").to_owned()));
    }
    if path.is_empty() || path == "." || path.starts_with(['$', '#']) {
        return None;
    }
    let (class, prefix) = scope;
    Some((class.clone(), format!("{prefix}{path}")))
}

fn read_view(file: &Path, found: &mut BTreeSet<Binding>) {
    let text = std::fs::read_to_string(file).unwrap();
    let document = Document::parse(text.trim_start_matches('\u{feff}')).unwrap();
    let name = file.file_name().unwrap().to_string_lossy().into_owned();
    visit(document.root_element(), &(String::new(), String::new()), &name, &document, found);
}

fn visit(node: Node, outer: &(String, String), file: &str, document: &Document, found: &mut BTreeSet<Binding>) {
    let place = format!("{file}:{}", document.text_pos_at(node.range().start).row);
    let tag = node.tag_name().name();
    let mut scope = outer.clone();
    if tag == "DataTemplate"
        && let Some(class) = node.attribute("DataType")
    {
        scope = (class_name(class), String::new());
    }
    if let Some((path, ..)) = node.attribute("DataContext").and_then(read_binding)
        && let Some((class, path)) = locate(outer, &path)
    {
        found.insert(Binding {
            scope: class.clone(),
            path: path.clone(),
            property: "DataContext".to_owned(),
            kind: None,
            written: false,
            place: place.clone(),
        });
        scope = (class, format!("{path}."));
    }
    if let Some(class) = node.attribute((XAML, "DataType")) {
        scope = (class_name(class), String::new());
    }
    for attribute in node.attributes().filter(|a| a.name() != "DataContext") {
        let Some((path, converted, one_way)) = read_binding(attribute.value()) else {
            continue;
        };
        let property = attribute.name();
        add(&scope, &path, property, converted, one_way, tag, &place, found);
    }
    // `<Binding Path="…"/>` d'une liaison multiple.
    if tag == "Binding"
        && let Some(path) = node.attribute("Path")
    {
        add(&scope, path, "Path", true, true, tag, &place, found);
    }
    for child in node.children().filter(Node::is_element) {
        visit(child, &scope, file, document, found);
    }
}

#[expect(clippy::too_many_arguments)]
fn add(
    scope: &(String, String),
    path: &str,
    property: &str,
    converted: bool,
    one_way: bool,
    tag: &str,
    place: &str,
    found: &mut BTreeSet<Binding>,
) {
    let Some((class, full)) = locate(scope, path) else { return };
    if class.is_empty() {
        return;
    }
    let negated = path.trim().starts_with('!');
    let kind = match property {
        _ if converted => None,
        _ if negated => Some(Kind::Bool),
        "IsVisible" | "IsEnabled" | "IsChecked" | "IsOpen" | "IsHitTestVisible" | "IsLoopEnabled" => Some(Kind::Bool),
        name if name.starts_with("Classes.") => Some(Kind::Bool),
        "ItemsSource" => Some(Kind::List),
        "Command" => Some(Kind::Command),
        _ => None,
    };
    let two_way = match property {
        "Text" => tag == "TextBox",
        // Le cadran montre le creneau choisi ; il ne le choisit que par sa commande.
        "SelectedIndex" => tag != "ClockWheel",
        "SelectedItem" | "IsChecked" => true,
        "Value" => !matches!(tag, "ProgressBar" | "Setter"),
        _ => false,
    };
    found.insert(Binding {
        scope: class,
        path: full,
        property: property.to_owned(),
        kind,
        written: two_way && !one_way && !negated,
        place: place.to_owned(),
    });
}

/// Ce que donne une liaison sur les objets connus.
#[derive(Default)]
struct Verdict {
    reached: bool,
    failure: Option<String>,
}

fn follow(binding: &Binding, from: &Data, verdict: &mut Verdict, met: &mut Vec<Data>) {
    let mut owner = from.clone();
    let names: Vec<&str> = binding.path.split('.').collect();
    for (index, name) in names.iter().enumerate() {
        let Some(value) = owner.member(name) else {
            verdict.failure = Some(format!("{} n'a pas de membre {name}", owner.type_name()));
            return;
        };
        match &value {
            Value::Data(data) => met.push(data.clone()),
            Value::List(items) => met.extend(items.iter().filter_map(|item| item.as_data().cloned())),
            _ => {}
        }
        if index + 1 == names.len() {
            verdict.reached = true;
            if binding.kind.is_some_and(|kind| !kind.accepts(&value)) {
                verdict.failure = Some(format!("{name} n'est pas du bon genre : {value:?}"));
            } else if binding.written && !owner.assign(name, &value) {
                verdict.failure = Some(format!("{name} ne s'ecrit pas"));
            }
            return;
        }
        match value.as_data() {
            Some(next) => owner = next.clone(),
            None => return,
        }
    }
}

fn check(bindings: &BTreeSet<Binding>, roots: Vec<Data>) -> String {
    let mut samples: Vec<Data> = Vec::new();
    let mut met = roots;
    // Chaque passe decouvre les objets que les liaisons rendent ; une classe se verifie sur quelques-uns seulement.
    while !met.is_empty() {
        let mut added = Vec::new();
        for data in met.drain(..) {
            let same_class = samples.iter().filter(|known| known.type_name() == data.type_name()).count();
            if same_class < 40 && !samples.contains(&data) {
                samples.push(data.clone());
                added.push(data);
            }
        }
        for data in &added {
            for binding in bindings.iter().filter(|binding| data.is_type(&binding.scope)) {
                follow(binding, data, &mut Verdict::default(), &mut met);
            }
        }
    }
    let mut report = String::new();
    for binding in bindings {
        let mut verdict = Verdict::default();
        let of_scope: Vec<_> = samples.iter().filter(|data| data.is_type(&binding.scope)).collect();
        for data in &of_scope {
            follow(binding, data, &mut verdict, &mut Vec::new());
        }
        let problem = match (verdict.failure, verdict.reached) {
            (Some(failure), _) => failure,
            (None, true) => continue,
            (None, false) if of_scope.is_empty() => "aucun objet de cette classe".to_owned(),
            (None, false) => "toujours nul en chemin".to_owned(),
        };
        let _ = writeln!(
            report,
            "  {} {}=\"{{{} › {}}}\" : {problem}",
            binding.place, binding.property, binding.scope, binding.path
        );
    }
    report
}

/// Le poste dans tous les etats que ses vues montrent. Il est rendu avec eux : ses ViewModels vivent autant que lui.
fn samples() -> (Vec<DemoPost>, Vec<Data>) {
    let updates = updates::ready_service();
    let offered = updates.clone();
    let screens = screens::all().with("parametres", move |site| {
        let options = PosteSettingsOptions {
            updates: Some(offered.clone()),
            ..PosteSettingsOptions::default()
        };
        PosteSettingsScreenViewModel::new(site, options)
    });
    let post = DemoPost::open(PostOptions {
        updates: Some(updates.clone()),
        screens,
        ..PostOptions::default()
    });
    let mut roots = vec![Data::new(post.shell.clone()), Data::new(post.root.clone())];
    // Les listes que les vues citent par leur nom de classe.
    for (_, value) in static_members() {
        if let Value::List(items) = value {
            roots.extend(items.iter().filter_map(|item| item.as_data().cloned()));
        }
    }

    roots.push(editors(&post));
    let on_air = station_hosting_states::ON_AIR;
    let stations = ["RADIO", "ANTENNE-2", "ANTENNE-3", "ANTENNE-4", "ANTENNE-5", "ANTENNE-6"].map(|code| station(code, "Ma Radio", on_air));
    let live = post.live(LiveOptions {
        stations: stations.to_vec(),
        ..LiveOptions::default()
    });
    let shell = &live.shell;
    shell.palette.open();
    shell.toasts.show("Message", Severity::Warning, Some("Détail"));
    // La question reste affichee tant que sa reponse est attendue.
    std::mem::forget(shell.dialogs.confirm(ConfirmRequest::destructive("Question", "Détail", "Verbe")));
    let main = post.main();
    main.refresh_hour_choices_command.execute(&Value::Null);
    shell.antenne.open_add_picker(None);
    wait_until("les resultats de la recherche", || {
        shell
            .antenne
            .add_picker
            .get()
            .is_some_and(|picker| !picker.media.results.is_empty())
    });
    let cell = main.cartwall.pages.get(0).unwrap().cells.get(0).unwrap();
    main.cartwall.open_picker(&cell);
    wait_until("les resultats du cart", || {
        main.cartwall.picker.get().is_some_and(|picker| !picker.media.results.is_empty())
    });
    let detached = DetachedScreenViewModel::new(shell.clone(), shell.current_screen().unwrap());
    let coming = shell.item("mediatheque").unwrap().screen.clone().unwrap();
    roots.extend([
        Data::new(live.shell.clone()),
        Data::new(detached),
        Data::new(coming.downcast::<ComingSoonScreenViewModel>().unwrap()),
    ]);

    airchecks(&post);
    roots.push(library(&post));
    roots.extend(preparation(&post));
    roots.extend(log(&post));
    settings(&post, live.shell.antenna());
    let help: Rc<HelpScreenViewModel> = post.shell.screen("aide").unwrap();
    help.query.set("antenne");

    let connect = ConnectViewModel::new(&post.config, ConnectOptions::default());
    connect.updates.set(Some(updates));
    connect.stations().extend(stations.map(StationItem::new));
    roots.push(Data::new(connect));
    (vec![post], roots)
}

/// Une pige a l'ecoute, un extrait, une heure cochee et des telechargements.
fn airchecks(post: &DemoPost) {
    let piges: Rc<AircheckScreenViewModel> = post.shell.screen("piges").unwrap();
    post.shell.navigate("piges");
    wait_until("les piges", || piges.airchecks.has_loaded.get());
    let day = piges.airchecks.days.get(1).unwrap();
    piges.airchecks.selected_day.set(day.clone());
    day.hours.get(8).unwrap().is_selected.set(true);
    post.files.file_to_save.replace(Some(post.data_dir.join("pige.mp3")));
    piges.airchecks.download_selected_command.execute(&Value::Null);
    wait_until("un telechargement", || piges.airchecks.has_downloads());
    let (listening, hour) = (piges.clone(), day.hours.get(10).unwrap());
    wait(async move { listening.listen(&hour).await });
    piges.mark_in_command.execute(&Value::Null);
}

/// Les reperes d'un titre, la transition vers le suivant, une voix pendant lui puis une autre apres lui, ouverts depuis la playlist. Rend la voix posee, que
/// l'ecran ne montre plus.
fn editors(post: &DemoPost) -> Data {
    let main = post.main();
    let lines = main.playlist.to_vec();
    let line = lines
        .into_iter()
        .find(|line| line.status.get() == ItemStatus::Queued && line.duration.total_seconds() > 60.0);
    main.selected_item.set(line);
    main.open_cue_editor_command.execute(&Value::Null);
    let cue: Rc<CueEditorScreenViewModel> = post.shell.screen("cue").unwrap();
    wait_until("l'editeur de cue", || cue.editor.get().is_some_and(|editor| !editor.is_busy.get()));
    main.open_mix_editor_command.execute(&Value::Null);
    let mix: Rc<MixEditorScreenViewModel> = post.shell.screen("mix").unwrap();
    wait_until("l'editeur de mix", || mix.editor.get().is_some_and(|editor| editor.is_loaded.get()));

    let voices: Rc<VoiceTrackScreenViewModel> = post.shell.screen("voicetrack").unwrap();
    main.open_voice_over_command.execute(&Value::Null);
    wait_until("la voix posee", || voices.is_over());
    let over = voices.over.get().unwrap();
    main.open_voice_track_between_command.execute(&Value::Null);
    wait_until("le voice track", || voices.is_between());
    let track = voices.track.get().unwrap();
    track.start_recording_command.execute(&Value::Null);
    wait_until("la prise", || track.is_recording());
    Data::new(over)
}

/// Une touche en cours de capture, un theme garde et un autre a l'essai, deux regles de console.
fn settings(post: &DemoPost, stations: Option<Rc<AntennaSwitcherViewModel>>) {
    let settings: Rc<PosteSettingsScreenViewModel> = post.shell.screen("parametres").unwrap();
    settings.stations.set(stations);
    let line = settings.shortcut_lines().remove(0);
    settings.start_capture_command.execute(&line.row.to_value());
    let theme = &settings.theme_designer;
    for description in ["bleu nuit", "vert sapin"] {
        theme.keep_command.execute(&Value::Null);
        theme.description.set(description);
        theme.create_command.execute(&Value::Null);
    }
    assert!(theme.has_preview.get() && !theme.presets.is_empty());
    let console = settings.console();
    console.add_rule_command.execute(&Value::Null);
    let rule = console.selected_rule.get().unwrap();
    let signature = ConsoleSignature::new(&[2, 0, 1], None).unwrap();
    rule.on.set(Some(signature.clone()));
    rule.on_candidates.set(vec![signature]);
    console.discovered.push(Rc::new(console_settings_view_model::ConsoleDiscoveryRow {
        address: "192.0.2.50".to_owned(),
        text: "192.0.2.50 · vue il y a 1 s".to_owned(),
    }));
}

/// Un titre range dans plusieurs categories et sa fiche, « Déplacer vers… », les fenetres de saisie, un ajout de fichier. Rend le choix d'une categorie.
fn library(post: &DemoPost) -> Data {
    let library: Rc<MediaLibraryScreenViewModel> = post.shell.screen("mediatheque").unwrap();
    post.shell.navigate("mediatheque");
    let browser = &library.browser;
    wait_until("la mediatheque", || !browser.is_busy.get() && !browser.items.is_empty());
    let row = browser.items.to_vec().into_iter().find(|row| !row.is_missing()).unwrap();
    browser.selected_item.set(Some(row.clone()));
    let request = MediaCategoryMembershipRequest {
        ids: vec![row.id()],
        category_id: 4,
        ..MediaCategoryMembershipRequest::default()
    };
    let store = post.session.media.clone();
    wait(async move { store.set_secondary_category(&request).await }).unwrap();
    let (screen, id) = (library.clone(), row.id());
    wait(async move { screen.open_sheet(id).await });
    let sheet = library.sheet.get().unwrap();
    sheet.is_secondary_field_focused.set(true);
    assert!(!sheet.history.is_empty() && !sheet.secondary_tags.is_empty());
    assert!(!sheet.category_suggestions.is_empty() && !sheet.category_checks.is_empty());

    browser.move_to_command.execute(&Value::Null);
    library.new_folder_command.execute(&Value::Null);
    library.new_category_command.execute(&Value::Null);
    let sound = demo_media::synthesize(&post.data_dir.join("a-envoyer")).unwrap().remove(0);
    post.files.files.replace(Some(vec![sound.into()]));
    library.add_files_command.execute(&Value::Null);
    wait_until("la bande des ajouts", || !browser.imports.items.is_empty());

    let categories: Vec<_> = sheet.categories.to_vec().iter().map(|category| category.dto().clone()).collect();
    let picker = CategoryTreePickerViewModel::new();
    picker.set_categories(&categories);
    picker.open();
    Data::new(picker)
}

/// Les pages qui preparent la journee : une condition ouverte sur ses choix, un titre tire, des fenetres d'ajout, une exception, un rapport de campagne.
fn preparation(post: &DemoPost) -> Vec<Data> {
    let programming: Rc<ProgrammingScreenViewModel> = post.shell.screen("programmation").unwrap();
    post.shell.navigate("programmation");
    let null = Value::Null;

    programming.selected_tab.set(ProgrammingTab::Clocks);
    let clocks = programming.clocks().unwrap().downcast::<ClockEditorViewModel>().unwrap();
    wait_until("les horloges", || clocks.loaded.get() && !clocks.is_busy.get());
    clocks.select_clock(4);
    let condition = clocks.slots.to_vec().into_iter().find(|slot| slot.shows_branches()).unwrap();
    clocks.set_selected_slot(Some(condition.clone()));
    let case = condition.branches.get(0).unwrap();
    case.picker.open();
    post.tick_until("les elements d'un cas", || !case.picker.results.is_empty());
    condition.branches.get(1).unwrap().category_picker().open();
    let jingle = clocks.slots.get(0).unwrap();
    jingle.item_picker.open();
    post.tick_until("les elements d'un creneau", || !jingle.item_picker.results.is_empty());
    jingle.category_picker().open();
    jingle.category.set(clocks.choices.categories.get().first().cloned());

    programming.selected_tab.set(ProgrammingTab::Grid);
    let page = programming.grid_page().unwrap().downcast::<GridPageViewModel>().unwrap();
    wait_until("la grille", || !page.grid.clock_legend.is_empty() && !page.grid.is_busy.get());
    page.grid.open_context(&page.grid.cell(1, 8));
    page.grid.clear_cells_command.execute(&null);
    assert!(!page.issues.is_empty());
    page.grid.add_exception_command.execute(&null);
    wait_until("une exception", || !page.grid.exceptions.is_empty());

    programming.selected_tab.set(ProgrammingTab::Sequences);
    let sequences = programming.sequences().unwrap().downcast::<SequenceEditorViewModel>().unwrap();
    wait_until("les sequences", || !sequences.blocks.is_empty() && !sequences.is_busy.get());
    sequences.open_add_at(&sequences.blocks.get(0).unwrap(), 0);

    programming.selected_tab.set(ProgrammingTab::Rules);
    let rules = programming.rules().unwrap().downcast::<RulesEditorViewModel>().unwrap();
    wait_until("les regles", || !rules.categories.is_empty() && !rules.is_busy.get());

    programming.selected_tab.set(ProgrammingTab::Campaigns);
    let campaigns = programming.campaign_page().unwrap().downcast::<CampaignPageViewModel>().unwrap();
    wait_until("les campagnes", || !campaigns.items.is_empty() && !campaigns.campaign.is_busy.get());
    campaigns.campaign.report_command.execute(&null);
    wait_until("le rapport", || campaigns.show_report.get());

    let pages = [
        programming.clocks(),
        programming.grid_page(),
        programming.sequences(),
        programming.rules(),
        programming.campaign_page(),
    ];
    let pages = pages.into_iter().flatten().chain([Data::new(jingle), Data::new(case)]);
    pages.collect()
}

/// La journee de demain : ses conflits, son volet Médiathèque, « Ajouter des éléments », un tirage avec son rapport, et les voix a enregistrer. Rend ce que
/// les vues ne montrent qu'un a la fois.
fn log(post: &DemoPost) -> Vec<Data> {
    let programming: Rc<ProgrammingScreenViewModel> = post.shell.screen("programmation").unwrap();
    let (log, page, null) = (&programming.log, &programming.log_page, Value::Null);
    programming.selected_tab.set(ProgrammingTab::Log);
    wait_until("la journee", || !log.is_busy.get() && !log.hours.is_empty());
    log.next_day_command.execute(&null);
    wait_until("demain", || !log.is_busy.get() && !log.hours.is_empty());
    post.tick(2);
    page.open_conflict_help_command.execute(&null);
    page.ensure_media();
    page.open_add_picker();
    let picker = page.add_picker.get().unwrap();
    wait_until("les titres a ajouter", || !picker.results.is_empty() && picker.has_categories());
    let rows = picker.category_picker.all_rows();
    picker.category_picker.pick(rows.iter().find(|row| row.is_pickable.get()).unwrap());

    programming.open_generate();
    let dialog = programming.generate.get().unwrap();
    wait_until("l'apercu", || dialog.has_preview.get());
    let rows = dialog.preview_groups.to_vec().into_iter().map(Data::new).collect::<Vec<_>>();
    dialog.overwrite.set(true);
    dialog.run_command.execute(&null);
    wait_until("le rapport", || !dialog.is_busy.get() && dialog.has_report());

    let voices = &programming.voice_page;
    programming.selected_tab.set(ProgrammingTab::VoiceTracks);
    wait_until("les voix", || !voices.is_busy.get());
    voices.period.set(voices.periods[1].clone());
    wait_until("les voix de deux jours", || {
        !voices.is_busy.get() && voices.days() == 2 && !voices.rows.is_empty()
    });
    let voices = voices
        .rows
        .to_vec()
        .iter()
        .filter_map(|row| row.to_value().as_data().cloned())
        .collect::<Vec<_>>();
    rows.into_iter()
        .chain(voices)
        .chain([Data::new(dialog), Data::new(picker)])
        .collect()
}

fn files() -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for view in VIEWS {
        let path = views::desktop().join(view);
        if path.is_file() {
            files.push(path);
            continue;
        }
        let folder = std::fs::read_dir(&path).unwrap().map(|entry| entry.unwrap().path());
        files.extend(folder.filter(|file| file.extension().is_some_and(|e| e == "axaml")));
    }
    files
}

#[test]
fn every_binding_of_the_views_finds_its_member() {
    let mut bindings = BTreeSet::new();
    for file in files() {
        read_view(&file, &mut bindings);
    }
    assert!(bindings.len() > 500, "{} liaisons lues", bindings.len());
    let (_posts, roots) = samples();
    let report = check(&bindings, roots);
    assert!(report.is_empty(), "{} liaisons, sans membre :\n{report}", bindings.len());
}
