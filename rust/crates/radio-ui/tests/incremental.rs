//! Refaire seulement ce qui change donne la meme mise en page et la meme image que tout refaire.

mod common;

use radio_ui::{
    registry::{PropertyId, properties as p},
    tree::{ElementId, Source, Tree},
    value::{Brush, Color, Size, Thickness, Value},
};
use skia_safe::{Color as SkColor, IRect, Image, Rect, Surface};

/// Changements essayes par vue.
const STEPS: usize = 20;

/// Fond de l'image.
const BACKGROUND: SkColor = SkColor::BLACK;

/// Suite pseudo-aleatoire qui ne change pas d'une execution a l'autre.
struct Random(u32);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (self.0 >> 16) as usize % limit
    }
}

fn elements(tree: &Tree) -> Vec<ElementId> {
    let mut found = Vec::new();
    let mut pending = vec![tree.root().unwrap()];
    while let Some(id) = pending.pop() {
        found.push(id);
        pending.extend(&tree.element(id).visual_children);
    }
    found
}

/// Un changement comme un ViewModel, un style ou la souris en font.
fn change(tree: &mut Tree, random: &mut Random) -> String {
    let all = elements(tree);
    let id = all[random.below(all.len())];
    let set = |tree: &mut Tree, property: PropertyId, value: Value| tree.set_value(id, property, Source::Value(value));
    let number = random.below(40) as f64;
    let what = random.below(10);
    match what {
        0 => set(tree, p::OPACITY, Value::Double(1.0 - number / 50.0)),
        1 => set(tree, p::IS_VISIBLE, Value::Bool(number < 24.0)),
        2 => set(tree, p::MARGIN, Value::Thickness(Thickness::uniform(number / 4.0))),
        3 => set(tree, p::TEXT, Value::text(&format!("Titre {number}"))),
        4 => set(tree, p::WIDTH, Value::Double(20.0 + number * 5.0)),
        5 | 6 => {
            let color = Color::from_argb(0xff00_0000 | (number as u32 * 0x0006_0503));
            set(
                tree,
                if what == 5 { p::BACKGROUND } else { p::FOREGROUND },
                Value::Brush(Brush::new(color)),
            );
        }
        7 => tree.set_class(id, ":pointerover", number < 20.0),
        8 => tree.set_class(id, ":pressed", number < 20.0),
        _ => tree.clear_value(id, p::MARGIN),
    }
    format!("{} : changement {what}", tree.registry().type_info(tree.element(id).type_id).name)
}

fn surface(size: Size) -> Surface {
    Surface::new_raster_n32_premul((size.width as i32, size.height as i32)).unwrap()
}

/// Refait tout, et rend l'image entiere.
fn whole(tree: &mut Tree, size: Size) -> Image {
    let mut surface = surface(size);
    surface.canvas().clear(BACKGROUND);
    tree.invalidate_all();
    tree.layout(size);
    tree.draw(surface.canvas());
    surface.image_snapshot()
}

/// Tout l'arbre, dessine a travers des rectangles. Skia lisse autrement un arrondi que la decoupe traverse : c'est a ce dessin-la qu'un dessin partiel
/// doit etre identique.
fn through(tree: &mut Tree, before: &Image, areas: &[IRect], size: Size) -> Image {
    let mut surface = surface(size);
    let canvas = surface.canvas();
    canvas.draw_image(before, (0, 0), None);
    for area in areas {
        canvas.save();
        canvas.clip_rect(Rect::from_irect(area), None, false);
        canvas.clear(BACKGROUND);
        tree.draw(canvas);
        canvas.restore();
    }
    surface.image_snapshot()
}

/// Un pixel change hors des rectangles redessines.
fn missed(old: &Image, new: &Image, areas: &[IRect]) -> Option<(i32, i32)> {
    let (old, new) = (old.peek_pixels().unwrap(), new.peek_pixels().unwrap());
    let inside = |x, y| {
        areas
            .iter()
            .any(|a| (a.left..a.right).contains(&x) && (a.top..a.bottom).contains(&y))
    };
    let pixels = (0..old.height()).flat_map(|y| (0..old.width()).map(move |x| (x, y)));
    pixels
        .into_iter()
        .find(|&(x, y)| old.get_color((x, y)) != new.get_color((x, y)) && !inside(x, y))
}

/// Fait des changements au hasard, et compare chaque fois a un dessin complet.
fn check(name: &str, tree: &mut Tree, size: Size, mut change: impl FnMut(&mut Tree) -> String) {
    let mut screen = surface(size);
    tree.redraw(screen.canvas(), BACKGROUND);
    let mut last = whole(tree, size);
    for step in 0..STEPS {
        let before = screen.image_snapshot();
        let what = format!("{name}, etape {step} : {}", change(tree));
        tree.layout(size);
        let areas = tree.redraw(screen.canvas(), BACKGROUND);
        let layout = common::describe(tree);

        let next = whole(tree, size);
        let fresh = common::describe(tree);
        let differs = fresh.iter().zip(&layout).find(|(a, b)| a != b);
        assert_eq!(differs, None, "{what}");
        assert_eq!(fresh.len(), layout.len(), "{what}");
        assert_eq!(missed(&last, &next, &areas), None, "{what} : pixel oublie, {areas:?}");
        let expected = through(tree, &before, &areas, size);
        let difference = common::compare_images(&screen.image_snapshot(), &expected);
        assert_eq!(difference.pixels, 0, "{what} : {difference:?}");
        last = next;
    }
}

#[test]
fn a_partial_update_is_identical_to_a_whole_one() {
    let ui = common::application();
    let size = Size::new(1280.0, 720.0);
    for name in ["AntenneScreenView", "ShellView", "SettingsScreenView", "ConsolePage"] {
        let mut random = Random(7);
        let mut tree = common::open_screen(&ui, name, size, 1.0);
        check(name, &mut tree, size, |tree| change(tree, &mut random));
    }
}

/// Un contenu remplace par un plus petit, ou retire : ce qu'il montrait ailleurs disparait.
#[test]
fn what_is_removed_leaves_nothing_behind() {
    const CONTENT: &str = r#"<Panel>
        <Border Width="300" Height="200" Background="Red" HorizontalAlignment="Left" VerticalAlignment="Top" />
        <Border Width="300" Height="100" Background="Blue" HorizontalAlignment="Right" VerticalAlignment="Bottom" />
        <Border Width="40" Height="40" Background="Green" />
    </Panel>"#;
    let size = Size::new(800.0, 600.0);
    let mut tree = common::open_text(size, CONTENT, |_| {});
    tree.layout(size);
    let borders = elements(&tree)
        .into_iter()
        .filter(|id| (40.0..=300.0).contains(&tree.double(*id, p::WIDTH)));
    let mut borders: Vec<ElementId> = borders.collect();
    let mut screen = surface(size);
    tree.draw(screen.canvas().clear(BACKGROUND));
    assert_eq!(borders.len(), 3);
    while let Some(border) = borders.pop() {
        tree.remove(border);
        tree.layout(size);
        tree.redraw(screen.canvas(), BACKGROUND);
        let expected = whole(&mut tree, size);
        let difference = common::compare_images(&screen.image_snapshot(), &expected);
        assert_eq!(difference.pixels, 0, "{difference:?}");
    }
}

/// Ce qui change pendant qu'une partie est cachee se voit quand elle revient, et continue de changer ensuite.
#[test]
fn a_hidden_part_comes_back_up_to_date() {
    const CONTENT: &str = r#"<Grid ColumnDefinitions="Auto,*,Auto">
        <Border Name="Strip" Grid.Column="1" HorizontalAlignment="Center" VerticalAlignment="Center" MaxWidth="460" ClipToBounds="True">
            <Grid ColumnDefinitions="Auto,*,Auto">
                <TextBlock Name="Title" Grid.Column="1" MaxWidth="240" TextTrimming="CharacterEllipsis" />
                <TextBlock Name="Time" Grid.Column="2" />
            </Grid>
        </Border>
    </Grid>"#;
    let size = Size::new(800.0, 60.0);
    let set = |tree: &mut Tree, name: &str, property: PropertyId, value: Value| {
        let id = elements(tree)
            .into_iter()
            .find(|id| tree.element(*id).name.as_deref() == Some(name))
            .unwrap();
        tree.set_value(id, property, Source::Value(value));
    };
    let show = |tree: &mut Tree, is_visible: bool, step: usize| {
        set(tree, "Strip", p::IS_VISIBLE, Value::Bool(is_visible));
        set(tree, "Title", p::TEXT, Value::text(&"Titre ".repeat(1 + step % 4)));
        set(tree, "Time", p::TEXT, Value::text(&step.to_string()));
        tree.layout(size);
    };
    let mut tree = common::open_text(size, CONTENT, |_| {});
    let mut screen = surface(size);
    tree.draw(screen.canvas().clear(BACKGROUND));
    for (step, is_visible) in [1, 1, 0, 0, 1, 1, 1, 0, 1, 1].into_iter().enumerate() {
        show(&mut tree, is_visible == 1, step);
        tree.redraw(screen.canvas(), BACKGROUND);
        // Un arbre neuf : tout refaire dans celui-ci effacerait un calcul oublie.
        let mut fresh = common::open_text(size, CONTENT, |_| {});
        show(&mut fresh, is_visible == 1, step);
        let expected = whole(&mut fresh, size);
        let difference = common::compare_images(&screen.image_snapshot(), &expected);
        assert_eq!(difference.pixels, 0, "{step} : {difference:?}");
    }
}

/// Une tete de lecture, un niveau ou un marqueur qui bouge ne redessine que sa place, a toute echelle.
#[test]
fn an_instrument_draws_again_only_what_moved() {
    const CONTENT: &str = r#"<UniformGrid Columns="2" xmlns:c="using:Radio.Client.Desktop.Controls">
        <c:Waveform Tone="OnAir" CueOutMs="60000" IntroEndMs="9000" />
        <c:WaveformEditor DurationMs="60000" CueOutMs="58000" SegueMs="50000" IntroEndMs="9000" />
        <c:MixTimeline ViewLengthMs="60000" PrevCueOutMs="40000" SegueMs="30000" />
        <c:LevelMeter ShowScale="True" />
    </UniformGrid>"#;
    const MOVES: [(&str, &str); 8] = [
        ("Waveform", "PlayheadMs"),
        ("Waveform", "SegueMs"),
        ("WaveformEditor", "PlayheadMs"),
        ("WaveformEditor", "CueInMs"),
        ("WaveformEditor", "ViewStartMs"),
        ("MixTimeline", "PrevPlayheadMs"),
        ("MixTimeline", "SegueMs"),
        ("LevelMeter", "PeakLeftDb"),
    ];
    let size = Size::new(900.0, 640.0);
    for scale in [1.0, 1.25] {
        let mut tree = common::open_text(size, CONTENT, |_| {});
        tree.set_scale(scale);
        let peaks = Value::Bytes((0..3000_u32).map(|index| (index * 7919 % 230) as u8).collect());
        for name in ["Peaks", "PrevPeaks"] {
            for id in elements(&tree) {
                let owner = tree.element(id).type_id;
                if let Some(property) = tree.registry().find_property(owner, name) {
                    tree.set_value(id, property, Source::Value(peaks.clone()));
                }
            }
        }
        let mut random = Random(11);
        tree.layout(size);
        check(&format!("instruments x{scale}"), &mut tree, size, |tree| {
            let (kind, name) = MOVES[random.below(MOVES.len())];
            let kind_id = tree.registry().find_type("", kind).unwrap();
            let id = elements(tree).into_iter().find(|id| tree.element(*id).type_id == kind_id).unwrap();
            let property = tree.registry().find_property(kind_id, name).unwrap();
            let step = random.below(60) as f64;
            let value = if kind == "LevelMeter" {
                Value::Double(-step)
            } else {
                Value::Int(step as i64 * 970)
            };
            tree.set_value(id, property, Source::Value(value));
            format!("{kind}.{name} = {step}")
        });
    }
}
