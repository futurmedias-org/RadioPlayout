//! Theme du poste, sur de vrais pixels : tout l'ecran suit a chaud, le thème d'origine rend les memes couleurs, et le demarrage n'echoue jamais.

use std::{collections::HashMap, rc::Rc};

use radio_client_core::{
    ClientConfig,
    client_themes::{self, ThemePresetConfig},
};
use radio_client_desktop::{application, design, log::Log};
use radio_client_presentation::{
    editors::MixEditorScreenViewModel,
    library::MediaLibraryScreenViewModel,
    settings::{PosteSettingsPage, PosteSettingsScreenViewModel, ThemeDesignerViewModel},
    view_models::{ItemStatus, PlaylistItemViewModel},
};
use radio_contracts::{theme_guard, theme_manifest};
use radio_ui::{
    ui::Ui,
    value::{Color, Size, Value},
};
use skia_safe::{Color as SkColor, Surface};

use crate::harness::{Post, Scratch};

const NIGHT: &str = "bleu nuit avec des accents orange";
const SIZE: Size = Size {
    width: 1600.0,
    height: 900.0,
};

fn night() -> client_themes::Palette {
    let guarded = theme_guard::repair(Some(&client_themes::compose(NIGHT).unwrap().colors));
    assert!(guarded.is_accepted());
    guarded.colors
}

fn origin(key: &str) -> Color {
    Color::parse(&theme_manifest::find(key).unwrap().origin).unwrap()
}

fn current(ui: &Ui, key: &str) -> Color {
    let brush = ui.find_resource(key).and_then(|value| value.as_brush());
    brush.unwrap_or_else(|| panic!("{key}")).color()
}

/// Nombre de pixels de chaque couleur (rouge, vert, bleu).
type Pixels = HashMap<[u8; 3], i64>;

/// L'ecran du poste, tel que sa fenetre le garde d'une image a l'autre.
struct Screen(Surface);

impl Screen {
    fn new() -> Self {
        Self(Surface::new_raster_n32_premul((SIZE.width as i32, SIZE.height as i32)).unwrap())
    }

    /// Redessine ce qui a change, et compte les pixels de chaque couleur.
    fn paint(&mut self, post: &Post) -> Pixels {
        post.tick(4);
        let window = post.window();
        let mut tree = window.tree.borrow_mut();
        tree.layout(SIZE);
        tree.redraw(self.0.canvas(), SkColor::BLACK);
        let image = self.0.image_snapshot();
        let pixels = image.peek_pixels().unwrap();
        let mut counts = Pixels::new();
        for y in 0..pixels.height() {
            for x in 0..pixels.width() {
                let color = pixels.get_color((x, y));
                *counts.entry([color.r(), color.g(), color.b()]).or_default() += 1;
            }
        }
        counts
    }
}

fn count(pixels: &Pixels, color: Color) -> i64 {
    pixels.get(&[color.r, color.g, color.b]).copied().unwrap_or(0)
}

fn apply(post: &Post, palette: &client_themes::Palette) {
    design::apply(&post.ui, palette);
    post.host.theme_changed.raise(&());
}

/// Aucun fond d'origine ne reste en place.
#[track_caller]
fn assert_follows(pixels: &Pixels, what: &str) {
    for surface in theme_manifest::TEXT_SURFACES {
        let left = count(pixels, origin(surface));
        assert!(left < 150, "{what} : {left} pixels de {surface} sont restés à l'ancienne couleur");
    }
}

#[test]
fn every_brush_of_the_manifest_is_a_resource_with_its_origin_value() {
    let ui = application::interface().unwrap();
    for token in theme_manifest::brushes() {
        assert_eq!(current(&ui, &token.key), Color::parse(&token.origin).unwrap(), "{}", token.key);
    }
    for token in theme_manifest::fluent_accents() {
        let color = Color::parse(&token.origin).unwrap();
        assert_eq!(ui.find_resource(&token.key), Some(Value::Color(color)), "{}", token.key);
    }
}

#[test]
fn a_theme_recolors_the_open_screen_and_the_origin_gives_the_same_pixels_back() {
    let post = Post::demo();
    post.shell().navigate("mediatheque");
    let library = post.shell().screen::<MediaLibraryScreenViewModel>("mediatheque").unwrap();
    post.wait("la médiathèque", |_| !library.browser.items.is_empty());
    post.tick(20);
    let mut screen = Screen::new();
    let before = screen.paint(&post);
    assert!(count(&before, origin("Brush.Layer1")) > 1000, "des panneaux à l'écran");

    let palette = theme_guard::expand(&night());
    apply(&post, &palette);
    let themed = screen.paint(&post);
    assert!(count(&themed, origin("Brush.Layer1")) < 20);
    assert!(count(&themed, origin("Brush.Bg")) < 20);
    assert!(count(&themed, Color::parse(&palette["Brush.Layer1"]).unwrap()) > 1000);

    apply(&post, &design::origin_palette());
    let restored = screen.paint(&post);
    let moved: i64 = before
        .keys()
        .chain(restored.keys().filter(|color| !before.contains_key(*color)))
        .map(|color| (before.get(color).unwrap_or(&0) - restored.get(color).unwrap_or(&0)).abs())
        .sum();
    assert!(moved < 600, "seule l'horloge a pu bouger : {moved}");
}

#[test]
fn every_screen_follows_the_theme() {
    let post = Post::demo();
    apply(&post, &theme_guard::expand(&night()));
    let mut screen = Screen::new();
    for key in [
        "antenne",
        "cartoucheur",
        "programmation",
        "mediatheque",
        "piges",
        "cue",
        "mix",
        "voicetrack",
        "parametres",
        "aide",
    ] {
        post.shell().navigate(key);
        post.tick(30);
        assert_follows(&screen.paint(&post), key);
    }
}

#[test]
fn drawn_editors_follow_the_theme() {
    let post = Post::demo();
    let main = post.main();
    let queued = |line: &Rc<PlaylistItemViewModel>| line.status.get() == ItemStatus::Queued;
    main.selected_item.set(main.playlist.to_vec().into_iter().find(queued));
    post.tick(1);
    post.window().key("Ctrl+Shift+X");
    let mix = || post.shell().screen::<MixEditorScreenViewModel>("mix");
    post.wait("l'éditeur de mix", |_| {
        mix().is_some_and(|mix| mix.editor.get().is_some_and(|editor| editor.is_loaded.get()))
    });
    post.tick(10);
    let mut screen = Screen::new();
    assert!(count(&screen.paint(&post), origin("Brush.Bg")) > 1000);
    apply(&post, &theme_guard::expand(&night()));
    assert_follows(&screen.paint(&post), "mix");
}

fn designer(post: &Post) -> Rc<ThemeDesignerViewModel> {
    post.shell().navigate("parametres");
    let settings = post.shell().screen::<PosteSettingsScreenViewModel>("parametres").unwrap();
    settings.selected_page.set(PosteSettingsPage::Appearance);
    post.tick(5);
    settings.theme_designer.clone()
}

#[test]
fn a_described_theme_shows_at_once_and_comes_back_after_a_restart_once_kept() {
    let scratch = Rc::new(Scratch::new());
    let post = Post::demo_in(scratch.clone(), vec![crate::harness::screen(0, 1600, 900)]);
    let theme = designer(&post);
    let window = post.window();
    window.focus(window.named("ThemeDescription"));
    window.write(NIGHT);
    window.key("Enter");
    post.tick(5);
    assert!(theme.has_preview.get(), "Entrée compose le thème");
    let shown = current(&post.ui, "Brush.Layer1");
    assert_ne!(shown, origin("Brush.Layer1"), "l'aperçu s'applique à tout le poste");
    assert_eq!(current(&post.ui, "Brush.OnAir"), origin("Brush.OnAir"), "ON AIR ne change pas");
    assert!(scratch.read().theme_presets.is_empty(), "rien n'est gardé sans accord");

    window.click(window.named("ThemeKeep"));
    post.tick(5);
    post.wait("l'enregistrement", |_| scratch.read().theme_presets.len() == 1);
    assert_eq!(current(&post.ui, "Brush.Layer1"), shown);
    drop(post);

    let ui = application::interface().unwrap();
    let config = radio_client_core::SharedConfig::new(scratch.read());
    design::apply_at_startup(&ui, &config, &[], &Log::new(&scratch.0));
    assert_eq!(current(&ui, "Brush.Layer1"), shown);
}

/// Un theme garde dans les reglages du poste.
fn saved(scratch: &Scratch, change: impl FnOnce(&mut ClientConfig)) -> radio_client_core::SharedConfig {
    scratch.write(|config| {
        config.theme_presets.push(ThemePresetConfig {
            id: "a".to_owned(),
            name: "Nuit orange".to_owned(),
            colors: night(),
            ..ThemePresetConfig::default()
        });
        config.active_theme_id = Some("a".to_owned());
        change(config);
    });
    radio_client_core::SharedConfig::new(scratch.read())
}

#[test]
fn an_unreadable_theme_at_startup_falls_back_on_the_origin_and_says_why() {
    let changes: [fn(&mut ClientConfig); 3] = [
        |config| {
            let colors = &mut config.theme_presets[0].colors;
            let background = colors["Brush.Bg"].clone();
            colors.insert("Brush.Text.Primary".to_owned(), background);
        },
        |config| config.active_theme_id = Some("disparu".to_owned()),
        |config| config.theme_presets[0].colors = [("Brush.Bg".to_owned(), "n'importe quoi".to_owned())].into_iter().collect(),
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let scratch = Scratch::new();
        let config = saved(&scratch, change);
        let ui = application::interface().unwrap();
        design::apply_at_startup(&ui, &config, &[], &Log::new(&scratch.0));
        assert_eq!(current(&ui, "Brush.Layer1"), origin("Brush.Layer1"), "{index}");
        radio_client_presentation::abstractions::flush_disk();
        let written = std::fs::read_to_string(scratch.0.join("ui-errors.log")).unwrap_or_default();
        assert!(written.contains("thème d'origine"), "{index} : {written}");
    }
}

#[test]
fn the_origin_argument_leaves_the_theme_and_stays_there() {
    let scratch = Scratch::new();
    let config = saved(&scratch, |_| {});
    let ui = application::interface().unwrap();
    let args = ["--demo", design::ORIGIN_ARGUMENT].map(str::to_owned);
    design::apply_at_startup(&ui, &config, &args, &Log::new(&scratch.0));
    assert_eq!(current(&ui, "Brush.Layer1"), origin("Brush.Layer1"));
    let kept = scratch.read();
    assert_eq!(kept.active_theme_id, None);
    assert_eq!(kept.theme_presets.len(), 1, "le thème reste dans la liste");
}
