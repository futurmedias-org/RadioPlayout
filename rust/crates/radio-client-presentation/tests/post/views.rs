//! Les vrais fichiers `.axaml` du poste, ouverts par `radio-ui` sur les vrais ViewModels.

// Chaque fichier de test ne se sert que d'une partie de ce module.
#![allow(dead_code)]

use std::{fmt::Write, path::Path, path::PathBuf, rc::Rc, time::Duration};

use radio_client_presentation::static_members;
use radio_ui::{
    assets::FolderAssets,
    loader,
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    ui::Ui,
    value::{Size, Value},
};
use skia_safe::{AlphaType, Color, ColorType, Data as SkData, Image, ImageInfo, Surface, image::CachingHint};

const DEFAULT_FONT: &str = "avares://Radio.Client.Desktop/Design/Fonts#Inter";
/// Les references ont quatre decimales.
const LAYOUT_TOLERANCE: f64 = 0.001;

pub fn desktop() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/Client/Radio.Client.Desktop")
}

/// Session du client C#, ecrite par `tools/reference-ui`.
pub fn reference(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../radio-ui/tests/session").join(file)
}

/// L'application du poste, comme le client la prepare.
pub fn application() -> Rc<Ui> {
    let assets = FolderAssets::new().with("Radio.Client.Desktop", desktop());
    let ui = Ui::with_application(Rc::new(assets), DEFAULT_FONT, "avares://Radio.Client.Desktop/App.axaml");
    let mut ui = ui.unwrap_or_else(|error| panic!("{error}"));
    let motion = ui.load_motion("avares://Radio.Client.Desktop/Design/Styles/Motion.axaml");
    motion.unwrap_or_else(|error| panic!("{error}"));
    ui.set_reduced_motion(true);
    for folder in ["Controls", "Views"] {
        let views = ui.add_views(&format!("avares://Radio.Client.Desktop/{folder}"));
        views.unwrap_or_else(|error| panic!("{error}"));
    }
    for (name, value) in static_members() {
        ui.set_member(name, value);
    }
    Rc::new(ui)
}

/// Une vue ouverte sur un ViewModel. Une fenetre se montre telle quelle, une autre vue dans une fenetre de cette taille.
pub fn open(ui: &Rc<Ui>, view: &str, model: Value, size: Size) -> Tree {
    let mut tree = Tree::new(ui.clone());
    let uri = ui.view_named(view).unwrap_or_else(|| panic!("vue « {view} » introuvable"));
    let id = loader::load_view(&mut tree, &uri).unwrap_or_else(|error| panic!("{error}"));
    let window = if tree.is_a(id, t::WINDOW) {
        id
    } else {
        let window = tree.create(t::WINDOW);
        tree.add_logical(window, id);
        tree.set_value(window, p::CONTENT, Source::Value(Value::Element(id)));
        window
    };
    tree.set_root(window);
    tree.set_value(window, p::WIDTH, Source::Value(Value::Double(size.width)));
    tree.set_value(window, p::HEIGHT, Source::Value(Value::Double(size.height)));
    tree.set_value(window, p::DATA_CONTEXT, Source::Value(model));
    tree.layout(size);
    tree.advance(Duration::ZERO);
    let errors = ui.take_errors();
    assert!(errors.is_empty(), "{view} : {errors:?}");
    tree
}

fn describe(tree: &Tree, window: ElementId) -> Vec<String> {
    let mut lines = Vec::new();
    let mut pending = vec![(window, 0)];
    while let Some((id, depth)) = pending.pop() {
        let element = tree.element(id);
        let kind = &tree.registry().type_info(element.type_id).name;
        // L'outil de reference passe aussi cette couche tant qu'elle est vide.
        if &**kind == "AdornerLayer" && element.visual_children.is_empty() {
            continue;
        }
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

/// Premieres differences de mise en page avec un fichier de reference ; vide si tout est a sa place.
pub fn layout_differences(tree: &Tree, reference: &Path) -> String {
    let expected = std::fs::read_to_string(reference).unwrap_or_else(|error| panic!("{} : {error}", reference.display()));
    let expected: Vec<&str> = expected.lines().collect();
    let found = describe(tree, tree.root().unwrap());
    let mut report = String::new();
    for index in 0..expected.len().max(found.len()) {
        let (wanted, got) = (expected.get(index).copied(), found.get(index).map(String::as_str));
        if !wanted.zip(got).is_some_and(|(wanted, got)| same_line(wanted, got)) {
            let _ = writeln!(report, "  ligne {} : attendu {wanted:?}\n             obtenu  {got:?}", index + 1);
        }
        if report.lines().count() > 20 {
            break;
        }
    }
    report
}

fn same_line(wanted: &str, got: &str) -> bool {
    let (wanted, got): (Vec<&str>, Vec<&str>) = (wanted.split(' ').collect(), got.split(' ').collect());
    let same = |(a, b): (&&str, &&str)| {
        a == b || matches!((a.parse::<f64>(), b.parse::<f64>()), (Ok(a), Ok(b)) if (a - b).abs() <= LAYOUT_TOLERANCE)
    };
    wanted.len() == got.len() && wanted[..3] == got[..3] && wanted[3..].iter().zip(&got[3..]).all(same)
}

/// Nombre de pixels qui different d'une image de reference, et plus grand ecart d'une couleur. L'image obtenue est gardee pour etre regardee.
pub fn image_difference(tree: &mut Tree, size: Size, reference: &Path) -> (usize, u8) {
    let mut surface = Surface::new_raster_n32_premul((size.width as i32, size.height as i32)).unwrap();
    surface.canvas().clear(Color::BLACK);
    tree.draw(surface.canvas());
    let image = surface.image_snapshot();
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("poste");
    let _ = std::fs::create_dir_all(&folder);
    if let Some(data) = image.encode_to_data(skia_safe::EncodedImageFormat::PNG) {
        let _ = std::fs::write(folder.join(reference.file_name().unwrap()), data.as_bytes());
    }
    let expected = Image::from_encoded(SkData::new_copy(&std::fs::read(reference).unwrap())).unwrap();
    assert_eq!(image.dimensions(), expected.dimensions());
    pixels(&image)
        .iter()
        .zip(&pixels(&expected))
        .filter(|(a, b)| a != b)
        .fold((0, 0), |(count, largest), (a, b)| {
            let delta = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
            (count + 1, largest.max(delta))
        })
}

fn pixels(image: &Image) -> Vec<[u8; 4]> {
    let info = ImageInfo::new(image.dimensions(), ColorType::RGBA8888, AlphaType::Unpremul, None);
    let row = image.width() as usize * 4;
    let mut bytes = vec![0; row * image.height() as usize];
    assert!(image.read_pixels(&info, &mut bytes, row, (0, 0), CachingHint::Allow));
    bytes.as_chunks::<4>().0.to_vec()
}
