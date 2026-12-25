//! La session de demonstration donne aux vues ce que donne le client C#, au meme instant.
//!
//! `radio-ui/tests/session` vient de `reference-ui --session` : pour un ecran, tout ce que ses vues lisent des ViewModels, la mise en page et l'image.

use std::{collections::HashSet, fmt::Write, rc::Rc};

use chrono::{NaiveDate, TimeDelta};
use radio_client_presentation::library::MediaLibraryScreenViewModel;
use radio_client_presentation::programming::ProgrammingScreenViewModel;
use radio_ui::{
    model::Data,
    registry::properties as p,
    tree::{ElementId, Source, Tree},
    value::{Size, Value},
};
use serde_json::Value as Json;

use super::{
    harness::{DemoPost, PostOptions, settle, wait_until},
    screens, views,
};

const WINDOW: Size = Size::new(1280.0, 720.0);

/// Ecrans d'autres auteurs : la coquille n'en lit que la pastille.
const LATER: [&str; 1] = ["ProgrammingScreenViewModel"];

/// Lu par le code de sa vue, par aucune liaison.
const READ_BY_CODE: (&str, &str) = ("MediaLibraryScreenViewModel", "Settings");

struct Comparison<'a> {
    nodes: &'a [Json],
    seen: HashSet<u64>,
    /// Membres compares, hors listes et objets.
    compared: usize,
    failures: String,
}

impl Comparison<'_> {
    fn fail(&mut self, path: &str, wanted: &Json, got: &Value) {
        let wanted: String = wanted.to_string().chars().take(200).collect();
        let got: String = format!("{got:?}").chars().take(200).collect();
        let _ = writeln!(self.failures, "  {path} : attendu {wanted}, obtenu {got}");
    }

    fn value(&mut self, path: &str, wanted: &Json, got: &Value) {
        let same = match (wanted, got) {
            (Json::Object(tagged), _) => {
                let (tag, inner) = tagged.iter().next().unwrap();
                match (tag.as_str(), got) {
                    ("ref", Value::Data(data)) => return self.object(path, inner.as_u64().unwrap(), data),
                    ("number", Value::Double(_)) => inner.as_str() == Some(&got_number(got)),
                    ("time", Value::Time(seconds)) => (inner.as_str().unwrap().parse::<f64>().unwrap() - seconds).abs() < 1e-6,
                    ("bytes", Value::Bytes(bytes)) => {
                        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
                        inner.as_str().unwrap().eq_ignore_ascii_case(&hex)
                    }
                    (_, Value::Text(text)) => inner.as_str() == Some(text),
                    _ => false,
                }
            }
            (Json::Array(items), Value::List(list)) => {
                if items.len() != list.len() {
                    let _ = writeln!(
                        self.failures,
                        "  {path} : {} lignes attendues, {} obtenues",
                        items.len(),
                        list.len()
                    );
                }
                for (index, (wanted, got)) in items.iter().zip(list.iter()).enumerate() {
                    self.value(&format!("{path}[{index}]"), wanted, got);
                }
                return;
            }
            (Json::Null, Value::Null) => true,
            (Json::Bool(a), Value::Bool(b)) => a == b,
            (Json::String(a), Value::Text(b)) => **a == **b,
            (Json::Number(a), Value::Int(b)) => a.as_i64() == Some(*b),
            (Json::Number(a), Value::Double(b)) => (a.as_f64().unwrap() - b).abs() < 1e-5,
            _ => false,
        };
        self.compared += 1;
        if !same {
            self.fail(path, wanted, got);
        }
    }

    fn object(&mut self, path: &str, id: u64, got: &Data) {
        if !self.seen.insert(id) {
            return;
        }
        let nodes = self.nodes;
        let node = &nodes[id as usize];
        let kind = node["type"].as_str().unwrap();
        // Une action C# porte le nom de sa classe d'action.
        if !kind.contains("RelayCommand") && !LATER.contains(&kind) && got.type_name() != kind {
            let _ = writeln!(self.failures, "  {path} : classe {kind} attendue, {} obtenue", got.type_name());
        }
        for (name, wanted) in node["members"].as_object().into_iter().flatten() {
            let path = format!("{path}.{name}");
            match got.member(name) {
                Some(got) => self.value(&path, wanted, &got),
                None if (kind, name.as_str()) == READ_BY_CODE => {}
                None => {
                    let _ = writeln!(self.failures, "  {path} : membre absent de {}", got.type_name());
                }
            }
        }
        let with: Vec<&Json> = node["with"].as_array().into_iter().flatten().collect();
        if let (true, Some(can)) = (with.is_empty(), node["can"].as_bool()) {
            self.compared += 1;
            if got.can_execute(&Value::Null) != Some(can) {
                let _ = writeln!(
                    self.failures,
                    "  {path} : action possible = {can} attendu, {:?} obtenu",
                    got.can_execute(&Value::Null)
                );
            }
        }
        for given in with {
            let parameter = match &given[0] {
                Json::String(text) => Value::text(text),
                // Valeur d'enumeration ; un objet se verifie avec sa propre ligne.
                Json::Object(tagged) if tagged.contains_key("enum") => Value::text(tagged["enum"].as_str().unwrap()),
                _ => continue,
            };
            self.compared += 1;
            if got.can_execute(&parameter) != given[1].as_bool() {
                let _ = writeln!(
                    self.failures,
                    "  {path}({parameter:?}) : {} attendu, {:?} obtenu",
                    given[1],
                    got.can_execute(&parameter)
                );
            }
        }
    }
}

fn got_number(got: &Value) -> String {
    match got {
        Value::Double(number) if number.is_infinite() => if *number > 0.0 { "Infinity" } else { "-Infinity" }.to_owned(),
        Value::Double(number) if number.is_nan() => "NaN".to_owned(),
        Value::Double(number) => number.to_string(),
        _ => String::new(),
    }
}

/// Le poste au tour d'horloge ou `reference-ui` a pris l'ecran : trois a l'ouverture, puis quarante-quatre par ecran.
fn post_at(screen: &str, turns: u32) -> DemoPost {
    // Les niveaux simules, calcules de l'heure, donnent celle de l'image a 100 ns pres.
    let at = |second, nanos| {
        let day = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
        let time = day.and_hms_nano_opt(1, 36, second, nanos).unwrap();
        // Ces ecrans ont ete pris seuls, plus tard.
        let later = match screen {
            "mediatheque" => 2 * 3600 + 39 * 60 + 29,
            "programmation" => 5 * 3600 + 43 * 60 + 53,
            _ => 0,
        };
        time + TimeDelta::seconds(later)
    };
    let post = DemoPost::open(PostOptions {
        created: Some(at(24, 900_000_000)),
        now: Some(at(25, 789_990_400)),
        // La journee du LOG a fini d'arriver cinq secondes plus tard.
        screens: screens::at(at(if screen == "programmation" { 40 } else { 35 }, 0)),
        ..PostOptions::default()
    });
    post.wait_for_carts();
    post.tick(turns - 44 - 3);
    post.shell.navigate(screen);
    // Ce que l'ecran lit a son ouverture.
    if let Some(library) = post.shell.screen::<MediaLibraryScreenViewModel>(screen) {
        let browser = &library.browser;
        wait_until("la mediatheque", || !browser.items.is_empty() && !browser.is_busy.get());
    }
    settle();
    post.tick(44);
    post
}

/// `UpdateSortGlyphs`, code de la vue : l'en-tete de la colonne triee porte sa fleche.
fn show_library_sort(tree: &mut Tree, view: ElementId) {
    let grid = tree.find_name(view, "Grid").unwrap();
    let browser = tree
        .value(view, p::DATA_CONTEXT)
        .as_data()
        .and_then(|screen| screen.member("Browser"));
    let read = |name| browser.as_ref()?.as_data()?.member(name);
    let arrow = if read("SortDescending") == Some(Value::Bool(true)) {
        "▼"
    } else {
        "▲"
    };
    for column in tree.grid_columns(grid) {
        if Some(tree.value(column, p::COLUMN_TAG)) == read("SortKey") {
            let title = tree.value(column, p::COLUMN_HEADER);
            let title = format!("{}  {arrow}", title.as_text().unwrap());
            tree.set_value(column, p::COLUMN_HEADER, Source::Value(Value::text(&title)));
        }
    }
}

fn check(screen: &str, turns: u32, allowed_pixels: usize, allowed_delta: u8) {
    let post = post_at(screen, turns);
    let text = std::fs::read_to_string(views::reference(&format!("{screen}.json"))).unwrap();
    let nodes: Vec<Json> = serde_json::from_str(&text).unwrap();
    let mut comparison = Comparison {
        nodes: &nodes,
        seen: HashSet::new(),
        compared: 0,
        failures: String::new(),
    };
    let root = Data::new(post.root.clone());
    comparison.object("Root", 0, &root);
    assert!(comparison.failures.is_empty(), "\n{}", comparison.failures);
    assert!(comparison.compared > 200, "{} membres compares", comparison.compared);

    let ui = views::application();
    ui.set_ready_code("MediaLibraryScreenView", show_library_sort);
    let mut tree = views::open(&ui, "MainWindow", Value::Data(root), WINDOW);
    let layout = views::layout_differences(&tree, &views::reference(&format!("{screen}.layout")));
    assert!(layout.is_empty(), "mise en page differente\n{layout}");
    let (pixels, delta) = views::image_difference(&mut tree, WINDOW, &views::reference(&format!("{screen}.png")));
    println!(
        "{screen} : {} membres identiques, {pixels} pixels differents (ecart {delta})",
        comparison.compared
    );
    // Les chiffres de JetBrains Mono dependent de la FreeType du systeme, les arrondis de sa bibliotheque mathematique : voir `radio-ui/tests/session.rs`.
    assert!(
        pixels <= allowed_pixels + 5 && delta <= allowed_delta.max(3),
        "{pixels} pixels differents, ecart {delta}"
    );
}

#[test]
fn the_antenne_screen_shows_the_demo_session_like_the_csharp_client() {
    check("antenne", 47, 833, 23);
}

#[test]
fn the_cartwall_screen_shows_the_demo_session_like_the_csharp_client() {
    check("cartoucheur", 91, 0, 0);
}

#[test]
fn the_library_screen_shows_the_demo_session_like_the_csharp_client() {
    check("mediatheque", 47, 0, 0);
}

/// Une journee entiere du LOG : heures, lignes, ecrans, conflits et actions. Le code de la vue la fait defiler jusqu'a l'heure choisie : l'image se compare avec lui.
/// L'enregistreur de voix, le volet Médiathèque et les autres onglets ont leurs propres essais. Les donnees viennent de `reference-ui --session`, reduites a cet ecran.
#[test]
fn the_programming_screen_reads_the_demo_day_like_the_csharp_client() {
    let post = post_at("programmation", 47);
    let text = include_str!("../golden/programmation.json");
    let nodes: Vec<Json> = serde_json::from_str(text).unwrap();
    let mut comparison = Comparison {
        nodes: &nodes,
        seen: HashSet::new(),
        compared: 0,
        failures: String::new(),
    };
    let screen: Rc<ProgrammingScreenViewModel> = post.shell.screen("programmation").unwrap();
    comparison.object("Programmation", 0, &Data::new(screen));
    assert!(comparison.failures.is_empty(), "\n{}", comparison.failures);
    assert!(comparison.compared > 1800, "{} membres compares", comparison.compared);
}

#[test]
fn the_airchecks_screen_shows_the_demo_session_like_the_csharp_client() {
    check("piges", 223, 203, 15);
}

#[test]
fn the_help_screen_shows_the_demo_session_like_the_csharp_client() {
    check("aide", 311, 0, 0);
}

#[test]
fn the_settings_screen_shows_the_demo_session_like_the_csharp_client() {
    check("parametres", 267, 0, 0);
}
