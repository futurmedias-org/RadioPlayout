//! Comparaison avec les images et les mises en page du vrai Avalonia, produites par `tools/reference-ui`.

// Chaque fichier de test ne se sert que d'une partie de ce module.
#![allow(dead_code)]

use std::{
    fmt::Write,
    path::{Path, PathBuf},
    rc::Rc,
};

use radio_ui::{
    assets::FolderAssets,
    loader,
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    ui::Ui,
    value::{Size, Value},
};
use skia_safe::{AlphaType, Color, ColorType, Data, EncodedImageFormat, Image, ImageInfo, Surface, image::CachingHint};

/// Ecart de position accepte : les fichiers `.layout` ont quatre decimales.
const LAYOUT_TOLERANCE: f64 = 0.001;
const DEFAULT_FONT: &str = "avares://Radio.Client.Desktop/Design/Fonts#Inter";

/// Pixels qui peuvent differer dans une image, et de combien : la difference vient d'une bibliotheque du systeme et non de celle-ci.
#[derive(Debug, Clone, Copy, Default)]
pub struct Tolerance {
    pub pixels: usize,
    /// Plus grand ecart sur une composante de couleur.
    pub delta: u8,
}

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_owned()
}

pub fn client() -> PathBuf {
    root().join("../../../src/Client/Radio.Client.Desktop")
}

/// L'application telle que `reference-ui` la charge.
pub fn application() -> Rc<Ui> {
    let assets = FolderAssets::new()
        .with("Radio.Client.Desktop", client())
        .with("Golden", root().join("tests/golden"));
    let ui = Ui::with_application(Rc::new(assets), DEFAULT_FONT, "avares://Radio.Client.Desktop/App.axaml");
    let ui = ui.unwrap_or_else(|error| panic!("{error}"));
    for folder in ["Controls", "Views"] {
        let views = ui.add_views(&format!("avares://Radio.Client.Desktop/{folder}"));
        views.unwrap_or_else(|error| panic!("{error}"));
    }
    // Jour ou les references ont ete produites : le bouton d'un champ de date le montre.
    ui.set_member("DateTime.Today.Day", Value::Int(25));
    add_constants(&ui);
    ui.set_member("Samples.Peaks", Value::Bytes(sample_peaks().into()));
    Rc::new(ui)
}

/// Les memes pics que `tools/reference-ui/Samples.cs`.
fn sample_peaks() -> Vec<u8> {
    let mut state = 1u32;
    let peak = |index| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let level = if index / 250 % 3 == 1 { 90 } else { 170 };
        if (1400..1550).contains(&index) {
            0
        } else {
            level + (state >> 16 & 63) as u8
        }
    };
    (0..3000).map(peak).collect()
}

/// Membres statiques du client C# que les vues citent, lus dans son code.
fn add_constants(ui: &Ui) {
    let read = |file: &str| std::fs::read_to_string(root().join("../../../src").join(file)).unwrap();

    let totp = read("Shared/Radio.Contracts/Totp.cs");
    let constants = totp.lines().filter_map(|line| {
        let (name, text) = line.trim().strip_prefix("public const string ")?.split_once(" = \"")?;
        Some((name, text.strip_suffix("\";")?))
    });
    let issuer = constants.clone().find(|(name, _)| *name == "Issuer").map_or("", |(_, text)| text);
    for (name, text) in constants {
        let text = text.replace("\" + Issuer + \"", issuer);
        ui.set_member(&format!("TotpGuide.{name}"), Value::text(&text));
    }
    ui.set_member("LogHourViewModel.FreeLabel", Value::text("HEURE LIBRE"));

    let modes = read("Client/Radio.Client.Presentation/ViewModels/ConnectViewModel.cs");
    ui.set_member(
        "ConnectViewModel.Modes",
        records(&modes, "new ConnectModeOption(", &["Title", "Detail"]),
    );
    let help = read("Client/Radio.Client.Presentation/Help/HelpScreenViewModel.cs");
    let licences = &help[help.find("ThirdPartyLicense> Licenses =").unwrap()..];
    let licences = &licences[..licences.find("};").unwrap()];
    ui.set_member(
        "HelpScreenViewModel.Licenses",
        records(licences, "new(", &["Name", "Version", "License", "Use"]),
    );
}

/// Une donnee par ligne qui contient `constructor`, avec les textes entre guillemets pour membres.
fn records(source: &str, constructor: &str, members: &[&str]) -> Value {
    let lines = source.lines().filter_map(|line| line.trim().strip_prefix(constructor));
    let record = |line: &str| {
        Value::record(
            members
                .iter()
                .zip(line.split('"').skip(1).step_by(2))
                .map(|(name, text)| (*name, Value::text(text))),
        )
    };
    Value::List(lines.map(record).collect())
}

/// Charge un fichier de `tests/golden` comme l'outil de reference : dans une fenetre de 400 par 300 si ce n'en est pas une.
pub fn open(ui: &Rc<Ui>, uri: &str) -> Tree {
    let mut tree = Tree::new(ui.clone());
    let view = loader::load_view(&mut tree, uri).unwrap_or_else(|error| panic!("{error}"));
    if tree.is_a(view, t::WINDOW) {
        tree.set_root(view);
    } else {
        host(&mut tree, view, Size::new(400.0, 300.0));
    }
    tree.layout(window_size(&tree));
    let errors = ui.take_errors();
    assert!(errors.is_empty(), "{uri} : {errors:?}");
    tree
}

/// Vue du poste dans une fenetre d'une taille donnee, sans ViewModel, comme `reference-ui --screens`.
pub fn open_screen(ui: &Rc<Ui>, name: &str, size: Size, scale: f64) -> Tree {
    let mut tree = Tree::new(ui.clone());
    tree.set_scale(scale);
    let uri = ui.view_named(name).unwrap_or_else(|| panic!("vue « {name} » introuvable"));
    let view = loader::load_view(&mut tree, &uri).unwrap_or_else(|error| panic!("{error}"));
    host(&mut tree, view, size);
    tree.layout(size);
    let errors = ui.take_errors();
    assert!(errors.is_empty(), "{name} : {errors:?}");
    tree
}

/// Place une vue dans une fenetre d'une taille donnee.
pub fn host(tree: &mut Tree, view: ElementId, size: Size) {
    let window = tree.create(t::WINDOW);
    tree.set_value(window, p::WIDTH, Source::Value(Value::Double(size.width)));
    tree.set_value(window, p::HEIGHT, Source::Value(Value::Double(size.height)));
    tree.add_logical(window, view);
    tree.set_value(window, p::CONTENT, Source::Value(Value::Element(view)));
    tree.set_root(window);
}

pub fn window_size(tree: &Tree) -> Size {
    let root = tree.root().unwrap();
    Size::new(tree.double(root, p::WIDTH), tree.double(root, p::HEIGHT))
}

/// Un element par ligne, au format de `reference-ui`.
pub fn describe(tree: &Tree) -> Vec<String> {
    let mut lines = Vec::new();
    let mut pending = vec![(tree.root().unwrap(), 0)];
    while let Some((id, depth)) = pending.pop() {
        let element = tree.element(id);
        let kind = &tree.registry().type_info(element.type_id).name;
        let name = element.name.as_deref().filter(|name| !name.is_empty()).unwrap_or("-");
        if !tree.is_visible(id) {
            lines.push(format!("{depth} {kind} {name} cache"));
            continue;
        }
        let bounds = tree.bounds(id);
        lines.push(format!(
            "{depth} {kind} {name} {} {} {} {}",
            bounds.x, bounds.y, bounds.width, bounds.height
        ));
        pending.extend(element.visual_children.iter().rev().map(|child| (*child, depth + 1)));
    }
    lines
}

/// Differences de mise en page, les premieres seulement.
pub fn layout_differences(tree: &Tree, reference: &Path) -> String {
    let expected = std::fs::read_to_string(reference).unwrap_or_else(|error| panic!("{} : {error}", reference.display()));
    let expected: Vec<&str> = without_data_grid(expected.lines()).collect();
    let found = describe(tree);
    let found: Vec<&str> = without_data_grid(found.iter().map(String::as_str)).collect();
    let mut report = String::new();
    let mut count = 0;
    for index in 0..expected.len().max(found.len()) {
        let (wanted, got) = (expected.get(index).copied(), found.get(index).copied());
        if wanted.zip(got).is_some_and(|(wanted, got)| same_line(wanted, got)) {
            continue;
        }
        count += 1;
        if count <= 12 {
            let _ = writeln!(report, "  ligne {} : attendu {wanted:?}\n             obtenu  {got:?}", index + 1);
        }
        // Un element de trop ou de moins decale tout le reste.
        if wanted.map(shape) != got.map(shape) {
            break;
        }
    }
    report
}

/// Retire le contenu des `DataGrid`, qu'un autre paquet d'Avalonia construit et qui n'est pas encore porte.
fn without_data_grid<'a>(lines: impl Iterator<Item = &'a str>) -> impl Iterator<Item = &'a str> {
    let depth = |line: &str| line.split(' ').next().and_then(|depth| depth.parse::<u32>().ok()).unwrap_or(0);
    let mut grid = None;
    lines.filter(move |line| {
        if grid.is_some_and(|grid| depth(line) > grid) {
            return false;
        }
        grid = (line.split(' ').nth(1) == Some("DataGrid")).then(|| depth(line));
        true
    })
}

/// Profondeur, type et nom d'une ligne.
fn shape(line: &str) -> Vec<&str> {
    line.split(' ').take(3).collect()
}

fn same_line(wanted: &str, got: &str) -> bool {
    let numbers = |line: &str| -> Vec<f64> { line.split(' ').skip(3).filter_map(|n| n.parse().ok()).collect() };
    let (a, b) = (numbers(wanted), numbers(got));
    let hidden = |line: &str| line.ends_with(" cache");
    shape(wanted) == shape(got)
        && hidden(wanted) == hidden(got)
        && a.len() == b.len()
        && a.iter().zip(&b).all(|(a, b)| (a - b).abs() <= LAYOUT_TOLERANCE)
}

/// Image d'un arbre deja mis en page.
pub fn draw(tree: &Tree) -> Image {
    let size = window_size(tree);
    let pixels = |length: f64| (length * tree.scale()).ceil() as i32;
    let mut surface = Surface::new_raster_n32_premul((pixels(size.width), pixels(size.height))).unwrap();
    surface.canvas().clear(Color::BLACK);
    tree.draw(surface.canvas());
    surface.image_snapshot()
}

fn pixels(image: &Image) -> Vec<[u8; 4]> {
    let info = ImageInfo::new(image.dimensions(), ColorType::RGBA8888, AlphaType::Unpremul, None);
    let row = image.width() as usize * 4;
    let mut bytes = vec![0; row * image.height() as usize];
    assert!(image.read_pixels(&info, &mut bytes, row, (0, 0), CachingHint::Allow));
    bytes.as_chunks::<4>().0.to_vec()
}

/// Nombre de pixels differents, plus grand ecart, et rectangle qui les contient.
#[derive(Debug, Default)]
pub struct PixelDifference {
    pub total: usize,
    pub pixels: usize,
    pub delta: u8,
    pub area: Option<(i32, i32, i32, i32)>,
}

/// Ecart d'arrondi admis quand la bibliotheque mathematique du systeme n'est pas la glibc 2.41 des references : des fonctions y different du dernier bit.
/// Avec la 2.39 d'Ubuntu 24.04 : 5 pixels a 1 niveau pres et 4 pixels a 2 niveaux pres. Avec la 2.41, aucun ecart n'est admis.
pub fn rounding() -> Tolerance {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            safe fn gnu_get_libc_version() -> *const std::ffi::c_char;
        }
        // SAFETY: la glibc rend une chaine constante terminee par un zero.
        let version = unsafe { std::ffi::CStr::from_ptr(gnu_get_libc_version()) };
        if version.to_bytes() == b"2.41" {
            return Tolerance::default();
        }
    }
    Tolerance { pixels: 5, delta: 2 }
}

/// Compare une image a sa reference. L'image obtenue et la carte des differences sont gardees dans `target/golden`.
pub fn image_difference(image: &Image, reference: &Path) -> PixelDifference {
    let bytes = std::fs::read(reference).unwrap_or_else(|error| panic!("{} : {error}", reference.display()));
    let expected = Image::from_encoded(Data::new_copy(&bytes)).unwrap();
    assert_eq!(image.dimensions(), expected.dimensions(), "{}", reference.display());
    let width = image.width();
    let mut difference = PixelDifference {
        total: (width * image.height()) as usize,
        ..PixelDifference::default()
    };
    for (index, (a, b)) in pixels(image).iter().zip(&pixels(&expected)).enumerate() {
        if a == b {
            continue;
        }
        let delta = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
        let (x, y) = (index as i32 % width, index as i32 / width);
        difference.pixels += 1;
        difference.delta = difference.delta.max(delta);
        let (left, top, right, bottom) = difference.area.unwrap_or((x, y, x, y));
        difference.area = Some((left.min(x), top.min(y), right.max(x), bottom.max(y)));
    }
    save(image, reference);
    difference
}

fn save(image: &Image, reference: &Path) {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("golden");
    let _ = std::fs::create_dir_all(&folder);
    if let (Some(name), Some(data)) = (reference.file_name(), image.encode_to_data(EncodedImageFormat::PNG)) {
        let _ = std::fs::write(folder.join(name), data.as_bytes());
    }
}
