//! Ce que le code des vues (`Views/**/*.axaml.cs`) fait de leur taille et de leurs proprietes, sans ViewModel : classes de taille, largeur des colonnes,
//! tailles continues de l'ecran Antenne. Les nombres sont ceux du client C# et changent avec lui.

mod converters;
pub mod media_columns;
pub(crate) mod shortcuts;

use std::{collections::HashMap, rc::Rc};

pub(crate) use converters::register as register_converters;

use crate::{
    loader::{FileContext, LoadError},
    registry::{PropertyId, properties as p},
    style::{ResourceDictionary, Scope, Template},
    tree::{Binding, BindingSource, Converter, ElementId, Source, Tree},
    value::{GridDefinition, GridLength, GridUnit, Size, Thickness, Value},
    xaml,
};

/// Conventions de fenetre du systeme (`PlatformChrome.cs`) : place des boutons de la barre de titre, logo, touche de commande.
pub(crate) fn platform_members() -> HashMap<String, Value> {
    let is_mac = cfg!(target_os = "macos");
    let inset = if is_mac {
        Thickness::new(78.0, 0.0, 12.0, 0.0)
    } else {
        Thickness::new(0.0, 0.0, 138.0, 0.0)
    };
    [
        ("TitleBarInset", Value::Thickness(inset)),
        ("ShowTitleLogo", Value::Bool(!is_mac)),
        ("CommandKeyName", Value::text(if is_mac { "⌘" } else { "Ctrl" })),
        ("HasAudioDrivers", Value::Bool(is_mac || cfg!(windows))),
    ]
    .into_iter()
    .map(|(name, value)| (format!("PlatformChrome.{name}"), value))
    .collect()
}

/// Une vue construite et la taille que son code connait deja.
#[derive(Debug, Clone, Copy)]
pub(crate) struct View {
    pub element: ElementId,
    pub size: Size,
}

/// Previent le code des vues qui ont change de taille (`OnSizeChanged`). Rend vrai si l'une d'elles l'a fait.
pub(crate) fn update_sizes(tree: &mut Tree) -> bool {
    let mut views = tree.take_views();
    let mut changed = false;
    for view in &mut views {
        let size = tree.element(view.element).layout.bounds.size();
        if size != view.size {
            view.size = size;
            changed = true;
            resized(tree, view.element, size);
        }
    }
    tree.restore_views(views);
    changed
}

fn resized(tree: &mut Tree, view: ElementId, size: Size) {
    let name = tree.registry().type_info(tree.element(view).type_id).name.clone();
    let Size { width, height } = size;
    let narrow = width < 1300.0;
    let compact = width < 1400.0;
    let pick = |small: bool, a: f64, b: f64| if small { a } else { b };
    match &*name {
        "ShellView" => {
            tree.set_class(view, "compact", width < 1500.0);
            tree.set_class(view, "wide", width >= 1900.0);
            tree.set_class(view, "xwide", width >= 2400.0);
            tree.set_class(view, "short", height < 820.0);
        }
        "AntenneScreenView" => {
            set_resources(tree, view, antenna_sizes(size));
            tree.set_class(view, "compact", width < 1360.0);
            tree.set_class(view, "short", height < 760.0);
            tree.set_class(view, "wide", width >= 2100.0);
            tree.set_class(view, "medium", height < 1000.0);
            tree.set_class(view, "tall", height >= 1150.0);
            let share = GridLength {
                value: pick(width < 1360.0, 1.35, 1.45),
                unit: GridUnit::Star,
            };
            set_column(tree, view, 0, share);
        }
        "CartwallScreenView" => set_resources(tree, view, cartwall_sizes(size)),
        "AircheckScreenView" => {
            tree.set_class(view, "compact", compact);
            set_width(tree, view, 0, pick(compact, 190.0, 220.0));
            set_width(tree, view, 2, pick(compact, 330.0, 380.0));
        }
        "MediaLibraryScreenView" => {
            tree.set_class(view, "compact", compact);
            set_width(tree, view, 0, pick(compact, 204.0, 264.0));
            set_width(tree, view, 2, pick(compact, 268.0, 316.0));
        }
        "SettingsScreenView" => {
            tree.set_class(view, "compact", compact);
            set_width(tree, view, 0, pick(compact, 228.0, 260.0));
        }
        "HelpScreenView" => {
            tree.set_class(view, "compact", compact);
            set_width(tree, view, 0, pick(compact, 220.0, 250.0));
        }
        "DataGrid" => media_columns::fit(tree, view, 0),
        "CueEditorScreenView" | "MixEditorScreenView" => tree.set_class(view, "compact", compact),
        "ProgrammingScreenView" => {
            tree.set_class(view, "compact", compact);
            tree.set_class(view, "short", height < 680.0);
        }
        "GridPage" => {
            tree.set_class(view, "compact", narrow);
            set_width(tree, view, 1, pick(narrow, 290.0, 330.0));
        }
        "CampaignsPage" => set_width(tree, view, 0, pick(narrow, 250.0, 290.0)),
        "RulesPage" => set_width(tree, view, 0, pick(narrow, 380.0, 440.0)),
        "SequencesPage" => {
            set_width(tree, view, 0, pick(narrow, 190.0, 240.0));
            set_width(tree, view, 2, pick(narrow, 260.0, 300.0));
        }
        // Le volet de droite s'elargit quand la fenetre d'ajout s'ouvre (340 et 420) : c'est a l'etage `binding`, qui connait cet etat.
        "LogPage" => {
            tree.set_class(view, "compact", narrow);
            set_width(tree, view, 0, 228.0);
            set_width(tree, view, 2, pick(narrow, 280.0, 340.0));
        }
        "ClocksPage" => {
            tree.set_class(view, "compact", narrow);
            set_width(tree, view, 0, pick(narrow, 200.0, 240.0));
            set_width(tree, view, 2, pick(narrow, 320.0, 360.0));
            set(tree, view, "WheelHost", p::HEIGHT, Value::Double(pick(narrow, 230.0, 280.0)));
        }
        "VoiceTrackPage" => {
            tree.set_class(view, "compact", narrow);
            set(tree, view, "RecordNextKbd", p::IS_VISIBLE, Value::Bool(!narrow));
            // Etroit : les totaux passent sous la barre du jour.
            let (row, column, span) = if narrow { (1, 0, 4) } else { (0, 2, 1) };
            set(tree, view, "VtTotals", p::GRID_ROW, Value::Int(row));
            set(tree, view, "VtTotals", p::GRID_COLUMN, Value::Int(column));
            set(tree, view, "VtTotals", p::GRID_COLUMN_SPAN, Value::Int(span));
            let margin = if narrow {
                Thickness::new(4.0, 8.0, 0.0, 0.0)
            } else {
                Thickness::new(14.0, 0.0, 10.0, 0.0)
            };
            set(tree, view, "VtTotals", p::MARGIN, Value::Thickness(margin));
        }
        _ => {}
    }
}

fn set(tree: &mut Tree, view: ElementId, name: &str, property: PropertyId, value: Value) {
    if let Some(element) = tree.find_name(view, name) {
        tree.set_value(element, property, Source::Value(value));
    }
}

fn set_width(tree: &mut Tree, view: ElementId, index: usize, width: f64) {
    let length = GridLength {
        value: width,
        unit: GridUnit::Pixel,
    };
    set_column(tree, view, index, length);
}

/// Change une colonne de la grille `Body`, en gardant ses bornes.
fn set_column(tree: &mut Tree, view: ElementId, index: usize, length: GridLength) {
    let Some(body) = tree.find_name(view, "Body") else { return };
    let Value::GridDefinitions(columns) = tree.value(body, p::COLUMN_DEFINITIONS) else {
        return;
    };
    let mut columns: Vec<GridDefinition> = columns.to_vec();
    if let Some(column) = columns.get_mut(index) {
        column.length = length;
        tree.set_value(body, p::COLUMN_DEFINITIONS, Source::Value(Value::GridDefinitions(columns.into())));
    }
}

fn set_resources(tree: &mut Tree, view: ElementId, values: Vec<(&'static str, Value)>) {
    let dictionary = ResourceDictionary::default();
    for (key, value) in values {
        dictionary.set(key, value);
    }
    tree.set_resources(view, Rc::new(dictionary));
}

/// Taille de vue pour laquelle les nombres sont ecrits (`AntenneMetrics.cs`), et bornes du facteur qui les suit.
const REFERENCE: Size = Size::new(1516.0, 826.0);
const SMALL: f64 = 0.78;
const LARGE: f64 = 1.6;

fn factor(size: Size) -> f64 {
    const STEP: f64 = 0.02;
    let factor = (size.width / REFERENCE.width).min(size.height / REFERENCE.height).clamp(SMALL, 2.4);
    (factor / STEP).round_ties_even() * STEP
}

/// Taille intermediaire entre celle du plus petit ecran, celle de reference et celle du plus grand.
fn scaled(factor: f64, [small, reference, large]: [f64; 3]) -> f64 {
    if factor <= 1.0 {
        small + (reference - small) * (factor - SMALL) / (1.0 - SMALL)
    } else if factor <= LARGE {
        reference + (large - reference) * (factor - 1.0) / (LARGE - 1.0)
    } else {
        large * factor / LARGE
    }
}

fn cartwall_sizes(size: Size) -> Vec<(&'static str, Value)> {
    let factor = factor(size);
    let font = |sizes| Value::Double((scaled(factor, sizes) * 2.0).round_ties_even() / 2.0);
    vec![
        ("Cart.LabelFont", font([17.0, 22.0, 34.0])),
        ("Cart.KeyFont", font([10.5, 12.0, 15.0])),
        ("Cart.TimeFont", font([12.0, 14.0, 19.0])),
        ("Cart.AddIcon", Value::Double(scaled(factor, [18.0, 22.0, 30.0]).round_ties_even())),
    ]
}

fn antenna_sizes(size: Size) -> Vec<(&'static str, Value)> {
    const ROW_INSET: f64 = 12.0;
    const TYPE_GAP: f64 = 4.0;
    const TITLE_GAP: f64 = 8.0;
    let factor = factor(size);
    let pixels = |sizes| scaled(factor, sizes).round_ties_even();
    let font = |sizes| (scaled(factor, sizes) * 2.0).round_ties_even() / 2.0;
    let time_font = font([12.5, 13.0, 15.0]);
    let time = (5.1 * time_font).round_ties_even();
    let kind = pixels([36.0, 38.0, 46.0]);
    let title_left = ROW_INSET + time + TYPE_GAP + kind + TYPE_GAP + TITLE_GAP;
    let numbers = [
        ("Antenne.HardTime.Font", font([20.0, 24.0, 34.0])),
        ("Antenne.HardTime.AtFont", font([12.5, 14.0, 18.0])),
        ("Antenne.Action.Height", pixels([46.0, 54.0, 72.0])),
        ("Antenne.Action.Icon", pixels([15.0, 17.0, 22.0])),
        ("Antenne.Action.Font", font([12.0, 13.0, 16.0])),
        ("Antenne.Row.Height", pixels([28.0, 29.0, 34.0])),
        ("Antenne.Row.TimeFont", time_font),
        ("Antenne.Row.TitleFont", font([13.0, 14.0, 16.0])),
        ("Antenne.Col.Time", time),
        ("Antenne.Col.Type", kind + TYPE_GAP),
        ("Antenne.Col.Intro", (3.4 * time_font).round_ties_even()),
        ("Antenne.Col.Duration", (4.0 * time_font).round_ties_even()),
        ("Antenne.Col.End", (5.7 * time_font).round_ties_even()),
        ("Antenne.Col.State", pixels([92.0, 96.0, 124.0])),
        ("Antenne.Chip.Width", kind),
        ("Antenne.Chip.Height", pixels([16.0, 18.0, 22.0])),
        ("Antenne.Deck.HeroTime", pixels([54.0, 72.0, 120.0])),
        ("Antenne.Deck.HeroTitle", font([20.0, 24.0, 34.0])),
        ("Antenne.Deck.HeroArtist", font([15.0, 15.0, 20.0])),
        ("Antenne.Deck.HeroInfo", font([13.0, 13.0, 16.0])),
        ("Antenne.Deck.NextTitle", font([16.0, 16.0, 20.0])),
        ("Antenne.Deck.NextFact", font([15.0, 17.0, 22.0])),
        ("Antenne.Deck.Time", font([18.0, 26.0, 34.0])),
        ("Antenne.Deck.WaveMin", pixels([20.0, 28.0, 28.0])),
        ("Antenne.Deck.WaveMax", pixels([90.0, 130.0, 200.0])),
        ("Antenne.Deck.WaveMaxSecondary", pixels([48.0, 64.0, 110.0])),
    ];
    let margins = [
        ("Antenne.Row.OverlayMargin", Thickness::new(title_left, 0.0, 0.0, 3.0)),
        ("Antenne.Row.HourEndMargin", Thickness::new(ROW_INSET + time, 1.0, 14.0, 3.0)),
    ];
    let numbers = numbers.into_iter().map(|(key, value)| (key, Value::Double(value)));
    numbers.chain(margins.map(|(key, value)| (key, Value::Thickness(value)))).collect()
}

/// Ce que le constructeur d'une vue ajoute a son fichier.
pub(crate) fn opened(tree: &mut Tree, view: ElementId) -> Result<(), LoadError> {
    let name = tree.registry().type_info(tree.element(view).type_id).name.clone();
    match &*name {
        // Les tailles de reference, en attendant la place reelle : la premiere mesure des lignes en depend.
        "AntenneScreenView" => set_resources(tree, view, antenna_sizes(REFERENCE)),
        "CartwallScreenView" => set_resources(tree, view, cartwall_sizes(REFERENCE)),
        "CategoryTreePicker" => category_tree_footer(tree, view),
        "ConnectView" => {
            let peaks = Value::Bytes(decorative_peaks().into());
            set(tree, view, "Decor", p::PEAKS, peaks);
            set(tree, view, "Decor", p::CUE_OUT_MS, Value::Int(30_000));
        }
        "MediaSheetView" => write_category_paths(tree, view, "CategoryBox")?,
        "MediaLibraryScreenView" => {
            write_category_paths(tree, view, "ImportCategoryBox")?;
            media_columns::opened(tree, view);
        }
        _ => {}
    }
    if let Some(code) = tree.ui().code(&name) {
        code(tree, view);
    }
    if tree.ui().ready_code(&name).is_some() {
        tree.behaviours.unready.push(view);
    }
    Ok(())
}

/// Une vue va etre mesuree pour la premiere fois : elle est a sa place et connait son `DataContext`.
pub(crate) fn ready(tree: &mut Tree, view: ElementId) {
    let Some(place) = tree.behaviours.unready.iter().position(|unready| *unready == view) else {
        return;
    };
    tree.behaviours.unready.swap_remove(place);
    let name = tree.registry().type_info(tree.element(view).type_id).name.clone();
    if let Some(code) = tree.ui().ready_code(&name) {
        code(tree, view);
    }
}

/// Onde imaginaire de l'ecran de connexion : celle que `new Random(42)` donne au client C#.
fn decorative_peaks() -> Vec<u8> {
    let mut random = SeededRandom::new(42);
    let mut envelope = 0.5;
    let peak = |_| {
        envelope = f64::clamp(envelope + (random.next_double() - 0.5) * 0.1, 0.15, 1.0);
        (envelope * (0.6 + 0.4 * random.next_double()) * 255.0) as u8
    };
    (0..1500).map(peak).collect()
}

/// Suite de `System.Random` avec une graine (generateur soustractif de Knuth, que .NET garde pour la compatibilite).
struct SeededRandom {
    seeds: [i32; 56],
    next: usize,
}

impl SeededRandom {
    fn new(seed: i32) -> Self {
        let mut seeds = [0; 56];
        let mut last = 161_803_398 - seed.saturating_abs();
        seeds[55] = last;
        let mut current = 1;
        for index in 1..55 {
            let place = 21 * index % 55;
            seeds[place] = current;
            current = wrap(last - current);
            last = seeds[place];
        }
        for _ in 0..4 {
            for index in 1..56 {
                seeds[index] = wrap(seeds[index].wrapping_sub(seeds[1 + (index + 30) % 55]));
            }
        }
        Self { seeds, next: 0 }
    }

    fn next_double(&mut self) -> f64 {
        self.next = self.next % 55 + 1;
        let sample = self.seeds[self.next] - self.seeds[(self.next + 20) % 55 + 1];
        let sample = wrap(if sample == i32::MAX { sample - 1 } else { sample });
        self.seeds[self.next] = sample;
        f64::from(sample) * (1.0 / f64::from(i32::MAX))
    }
}

/// Ramene une difference negative parmi les nombres positifs.
fn wrap(number: i32) -> i32 {
    if number < 0 { number + i32::MAX } else { number }
}

/// `CategoryChoices.WritePaths` : une categorie s'ecrit par son chemin, que la donnee donne dans son membre `Path`. Sans categorie choisie, rien
/// n'est ecrit : la liaison ne doit pas lire le ViewModel de la page a la place.
fn write_category_paths(tree: &mut Tree, view: ElementId, name: &str) -> Result<(), LoadError> {
    const TEXT: &str = r#"<TextBlock xmlns="https://github.com/avaloniaui" Text="{Binding $parent[ContentPresenter].Content.Path}" TextTrimming="CharacterEllipsis" VerticalAlignment="Center"/>"#;
    let context = FileContext {
        uri: "CategoryChoices.cs".to_owned(),
        class: None,
        prefixes: Vec::new(),
    };
    let content = xaml::parse(TEXT).map_err(|error| LoadError::from_xaml(&context.uri, &error))?;
    let template = Template {
        content: Some(Rc::new(content)),
        data_type: None,
        context: Rc::new(context),
        scope: Scope::default(),
    };
    set(tree, view, name, p::ITEM_TEMPLATE, Value::Template(Rc::new(template)));
    Ok(())
}

/// `CategoryTreePicker.UpdateFooter` : le pied n'existe que si la page donne un bouton ou une phrase d'aide.
fn category_tree_footer(tree: &mut Tree, view: ElementId) {
    let kind = tree.element(view).type_id;
    let text = |name: &str| Binding {
        source: BindingSource::Ancestor {
            kind: Some(kind),
            level: 0,
        },
        path: vec![name.into()],
        ..Binding::default()
    };
    let given = |name: &str| Binding {
        converter: Some(Converter::Static("StringConverters.IsNotNullOrEmpty".into())),
        fallback: Some(Value::Bool(false)),
        ..text(name)
    };
    let either = Binding {
        source: BindingSource::Multiple,
        parts: vec![Rc::new(given("AcceptText")), Rc::new(given("HintText"))],
        converter: Some(Converter::Static("BoolConverters.Or".into())),
        ..Binding::default()
    };
    for (name, property, binding) in [
        ("AcceptLabel", p::TEXT, text("AcceptText")),
        ("AcceptButton", p::IS_VISIBLE, given("AcceptText")),
        ("HintLine", p::TEXT, text("HintText")),
        ("HintLine", p::IS_VISIBLE, given("HintText")),
        ("Footer", p::IS_VISIBLE, either),
    ] {
        if let Some(element) = tree.find_name(view, name) {
            tree.set_value(element, property, Source::Binding(Rc::new(binding)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_random_follows_dotnet() {
        let mut random = SeededRandom::new(42);
        let numbers = [0.668_106_465_911_542_3, 0.140_907_298_373_480_16, 0.125_518_289_453_125_7];
        for number in numbers {
            assert!((random.next_double() - number).abs() < 1e-15);
        }
    }
}
