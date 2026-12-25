//! Le poste avec les donnees de sa session de demonstration a la mise en page et l'image du client C#.
//!
//! `tests/session` vient de `reference-ui --session <dossier> 1280 720 antenne ...` : l'image, la mise en page et les ViewModels de chaque ecran au meme
//! instant. `RADIO_UI_REDUCE=1` retire des ViewModels ce qu'aucune vue ne lit.

mod common;

use std::{fmt::Write, path::PathBuf, time::Duration};

use common::{Tolerance, session::Session};
use radio_ui::{
    loader,
    registry::properties as p,
    tree::{Source, Tree},
    value::{Size, Value},
};

const WINDOW: Size = Size::new(1280.0, 720.0);

fn folder() -> PathBuf {
    std::env::var("RADIO_UI_SESSION").map_or_else(|_| common::root().join("tests/session"), PathBuf::from)
}

fn open(name: &str) -> (Tree, Session) {
    let ui = common::application();
    for mode in ["Auto", "Assist", "Live"] {
        ui.set_member(&format!("PlayoutMode.{mode}"), Value::text(mode));
    }
    common::library::install(&ui);
    let session = Session::load(&folder().join(format!("{name}.json")));
    let mut tree = Tree::new(ui.clone());
    let uri = ui.view_named("MainWindow").unwrap();
    let window = loader::load_view(&mut tree, &uri).unwrap_or_else(|error| panic!("{error}"));
    tree.set_root(window);
    for (property, length) in [(p::WIDTH, WINDOW.width), (p::HEIGHT, WINDOW.height)] {
        tree.set_value(window, property, Source::Value(Value::Double(length)));
    }
    tree.set_value(window, p::DATA_CONTEXT, Source::Value(session.root()));
    tree.layout(WINDOW);
    tree.advance(Duration::ZERO);
    let errors = ui.take_errors();
    assert!(errors.is_empty(), "{name} : {errors:?}");
    (tree, session)
}

/// Ecrans compares, avec ce que la FreeType du systeme change aux chiffres de JetBrains Mono (voir `golden.rs`) : rien avec la 2.10.4.
const SCREENS: &[(&str, Tolerance)] = &[
    ("antenne", Tolerance { pixels: 833, delta: 23 }),
    ("cartoucheur", Tolerance { pixels: 0, delta: 0 }),
    ("mediatheque", Tolerance { pixels: 0, delta: 0 }),
    ("piges", Tolerance { pixels: 203, delta: 15 }),
    ("parametres", Tolerance { pixels: 0, delta: 0 }),
    ("aide", Tolerance { pixels: 0, delta: 0 }),
];

#[test]
fn every_screen_shows_the_demo_session_like_the_csharp_client() {
    let mut failures = String::new();
    for (name, tolerance) in SCREENS {
        let (mut tree, session) = open(name);
        let layout = common::layout_differences(&tree, &folder().join(format!("{name}.layout")));
        if !layout.is_empty() {
            let _ = writeln!(failures, "{name} : mise en page differente\n{layout}");
        }
        let image = common::draw(&mut tree);
        if std::env::var_os("RADIO_UI_REDUCE").is_some() {
            session.save_what_was_read(&folder().join(format!("{name}.json")));
        }
        let difference = common::image_difference(&image, &folder().join(format!("{name}.png")));
        println!(
            "{name} : {} pixels, {} differents (ecart {})",
            difference.total, difference.pixels, difference.delta
        );
        let rounding = common::rounding();
        let allowed = Tolerance {
            pixels: tolerance.pixels + rounding.pixels,
            delta: tolerance.delta.max(rounding.delta),
        };
        if difference.pixels > allowed.pixels || difference.delta > allowed.delta {
            let _ = writeln!(failures, "{name} : image differente {difference:?}");
        }
    }
    assert!(failures.is_empty(), "\n{failures}");
}
