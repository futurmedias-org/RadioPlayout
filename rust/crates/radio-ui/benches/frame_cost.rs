//! Cout d'une image : ouverture d'une vue, mise en page complete, puis changement d'une seule valeur.
//!
//! `cargo bench -p radio-ui --bench frame_cost`

#[path = "../tests/common/mod.rs"]
mod common;

use std::time::{Duration, Instant};

use radio_ui::{
    loader,
    registry::{TypeId, properties as p},
    tree::{ElementId, Source, Tree},
    value::{Size, Value},
};
use skia_safe::{Canvas, Color, Surface};

fn mean(count: u32, mut run: impl FnMut(u32)) -> Duration {
    let start = Instant::now();
    for index in 0..count {
        run(index);
    }
    start.elapsed() / count
}

fn main() {
    let ui = common::application();
    let size = Size::new(1920.0, 1080.0);
    for name in [
        "ShellView",
        "AntenneScreenView",
        "MediaLibraryScreenView",
        "ConsolePage",
        "SettingsScreenView",
    ] {
        let open = mean(5, |_| {
            common::open_screen(&ui, name, size, 1.0);
        });
        let mut tree = Tree::new(ui.clone());
        let uri = ui.view_named(name).unwrap();
        let view = loader::load_view(&mut tree, &uri).unwrap();
        common::host(&mut tree, view, size);
        tree.layout(size);
        let elements = common::describe(&tree).len();
        let root = tree.root().unwrap();
        let mut surface = Surface::new_raster_n32_premul((size.width as i32, size.height as i32)).unwrap();
        let change = mean(50, |index| {
            tree.set_value(root, p::OPACITY, Source::Value(Value::Double(1.0 - f64::from(index % 2) / 100.0)));
            tree.layout(size);
        });
        let draw = mean(50, |_| tree.draw(surface.canvas()));
        println!("{name} : {elements} elements visibles, ouverture {open:?}, une valeur changee {change:?}, dessin {draw:?}");
        tree.redraw(surface.canvas(), Color::BLACK);
        for moving in MOVING {
            measure_moving(&mut tree, size, surface.canvas(), moving);
        }
    }

    // L'editeur de cue en plein ecran : sa tete de lecture ne redessine que la couche du dessus.
    let editor = r#"<c:WaveformEditor xmlns:c="using:Radio.Client.Desktop.Controls" DurationMs="180000" CueOutMs="180000" />"#;
    let mut tree = common::open_text(size, editor, |_| {});
    let mut surface = Surface::new_raster_n32_premul((size.width as i32, size.height as i32)).unwrap();
    tree.redraw(surface.canvas(), Color::BLACK);
    println!("Editeur de cue, 1920 x 1080 :");
    measure_moving(&mut tree, size, surface.canvas(), ("WaveformEditor", "PlayheadMs", MOVING[2].2));
}

/// Change une propriete du plus grand controle d'un type a chaque image.
fn measure_moving(tree: &mut Tree, size: Size, canvas: &mut Canvas, (kind, property, values): (&str, &str, Values)) {
    let kind_id = tree.registry().find_type("", kind).unwrap();
    let find = |tree: &Tree, name| tree.registry().find_property(kind_id, name).unwrap();
    let property = find(tree, property);
    let place = |id| tree.bounds(id).width * tree.bounds(id).height;
    let shown = elements_of(tree, kind_id);
    let Some(id) = shown.into_iter().max_by(|a, b| place(*a).total_cmp(&place(*b))) else {
        return;
    };
    if kind.starts_with("Waveform") {
        // Trois minutes de musique, a 50 pics par seconde.
        let peaks = (0..9000_u32).map(|index| (index * 7919 % 180 + 40) as u8).collect();
        for (name, value) in [
            ("Peaks", Value::Bytes(peaks)),
            ("CueOutMs", Value::Int(180_000)),
            ("Tone", Value::text("OnAir")),
        ] {
            if let Some(property) = tree.registry().find_property(kind_id, name) {
                tree.set_value(id, property, Source::Value(value));
            }
        }
        tree.layout(size);
        tree.redraw(canvas, Color::BLACK);
    }
    let mut pixels = 0;
    let frame = mean(200, |index| {
        tree.set_value(id, property, Source::Value(values(index)));
        tree.layout(size);
        let areas = tree.redraw(canvas, Color::BLACK);
        pixels = areas.iter().map(|area| area.width() * area.height()).sum();
    });
    println!(
        "  {kind} ({:?}) : {frame:?} par image, {pixels} pixels redessines",
        tree.bounds(id).size()
    );
}

type Values = fn(u32) -> Value;

/// Ce qui bouge a chaque image de l'interface : un vumetre, une horloge, une tete de lecture.
const MOVING: [(&str, &str, Values); 3] = [
    ("LevelMeter", "PeakLeftDb", |index| Value::Double(-30.0 + f64::from(index % 25))),
    ("TextBlock", "Text", |index| Value::text(&format!("12:34:{:02}", index % 60))),
    ("Waveform", "PlayheadMs", |index| Value::Int(i64::from(index) * 40)),
];

/// Elements visibles d'un type.
fn elements_of(tree: &Tree, kind: TypeId) -> Vec<ElementId> {
    let mut found = Vec::new();
    let mut pending = vec![tree.root().unwrap()];
    while let Some(id) = pending.pop() {
        if tree.is_visible(id) {
            if tree.element(id).type_id == kind && tree.bounds(id).width > 0.0 {
                found.push(id);
            }
            pending.extend(&tree.element(id).visual_children);
        }
    }
    found
}
