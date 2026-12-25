//! Les vues du poste, chargees telles quelles et sans ViewModel, ont la mise en page et l'image du client C#.
//!
//! Un dossier de `tests/screens` par fenetre, nomme par sa taille et l'echelle de l'ecran (`1280x720@150`), rempli par
//! `reference-ui --screens <dossier> 1280 720 150`. Une vue sans image n'y est comparee que par sa mise en page.

mod common;

use std::{fmt::Write, path::Path};

use radio_ui::value::Size;

#[test]
fn a_usual_window_is_identical_to_the_csharp_client() {
    compare("1280x720");
}

#[test]
fn an_enlarged_screen_is_identical_to_the_csharp_client() {
    compare("1280x720@150");
}

#[test]
fn a_large_window_is_identical_to_the_csharp_client() {
    compare("2560x1440");
}

/// Taille d'une fenetre et echelle de son ecran.
fn window(name: &str) -> (Size, f64) {
    let (size, percent) = name.split_once('@').unwrap_or((name, "100"));
    let (width, height) = size.split_once('x').unwrap();
    let number = |text: &str| text.parse::<f64>().unwrap();
    (Size::new(number(width), number(height)), number(percent) / 100.0)
}

fn compare(window_name: &str) {
    let ui = common::application();
    let (size, scale) = window(window_name);
    let folder = common::root().join("tests/screens").join(window_name);
    // `RADIO_UI_GOLDEN=Shell` ne compare que les vues dont le nom contient ce texte.
    let only = std::env::var("RADIO_UI_GOLDEN").unwrap_or_default();
    let mut failures = String::new();
    for name in views(&folder).into_iter().filter(|name| name.contains(&only)) {
        let mut tree = common::open_screen(&ui, &name, size, scale);
        let layout = common::layout_differences(&tree, &folder.join(format!("{name}.layout")));
        if !layout.is_empty() {
            let _ = writeln!(failures, "{name} : mise en page differente\n{layout}");
        }
        let image = folder.join(format!("{name}.png"));
        if !image.exists() {
            continue;
        }
        let difference = common::image_difference(&common::draw(&mut tree), &image);
        println!(
            "{window_name} {name} : {} pixels, {} differents (ecart {})",
            difference.total, difference.pixels, difference.delta
        );
        let allowed = common::rounding();
        if difference.pixels > allowed.pixels || difference.delta > allowed.delta {
            let _ = writeln!(failures, "{name} : image differente {difference:?}");
        }
    }
    assert!(failures.is_empty(), "\n{failures}");
}

fn views(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).unwrap();
    let mut names: Vec<String> = entries
        .filter_map(|entry| Some(entry.ok()?.file_name().to_str()?.strip_suffix(".layout")?.to_owned()))
        .collect();
    names.sort();
    assert!(!names.is_empty(), "{}", folder.display());
    names
}
