//! Chaque liaison des vues du poste trouve son membre dans les vrais ViewModels, du bon genre, et qui s'ecrit quand la vue l'ecrit.
//!
//! `radio-ui` ne signale pas une liaison qui ne trouve rien : elle est peut-etre seulement nulle. Les fichiers sont donc relus ici, et chaque chemin suivi depuis
//! des ViewModels vivants, montres dans tous leurs etats. Un ecran qui arrive ajoute son dossier a [`VIEWS`] et ses etats a [`samples`].

use std::{collections::BTreeSet, fmt::Write, path::Path};

use radio_client_presentation::{
    services::{ConfirmRequest, DialogService as _},
    shell::{ComingSoonScreenViewModel, DetachedScreenViewModel, Severity, ToastShow as _},
    view_models::{ConnectOptions, ConnectViewModel, StationItem},
};
use radio_contracts::station_hosting_states;
use radio_ui::{model::Data, value::Value};
use roxmltree::{Document, Node};

use super::{
    harness::{DemoPost, LiveOptions, PostOptions, station, wait_until},
    updates, views,
};

const VIEWS: [&str; 10] = [
    "Views/Shell/MainWindow.axaml",
    "Views/Shell/ShellView.axaml",
    "Views/Shell/DetachedScreenWindow.axaml",
    "Views/Shell/DialogLayer.axaml",
    "Views/Shell/ToastLayer.axaml",
    "Views/Shell/ShellStyles.axaml",
    "Views/Connect/ConnectView.axaml",
    "Views/Screens/ComingSoonScreenView.axaml",
    "Views/Antenne",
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
        "SelectedItem" | "SelectedIndex" | "IsChecked" => true,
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
    let post = DemoPost::open(PostOptions {
        updates: Some(updates.clone()),
        ..PostOptions::default()
    });
    let mut roots = vec![Data::new(post.shell.clone()), Data::new(post.root.clone())];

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

    let connect = ConnectViewModel::new(&post.config, ConnectOptions::default());
    connect.updates.set(Some(updates));
    connect.stations().extend(stations.map(StationItem::new));
    roots.push(Data::new(connect));
    (vec![post], roots)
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
