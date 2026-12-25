//! Chaque fichier de `tests/golden` donne la meme mise en page et la meme image que le vrai Avalonia.

mod common;

use std::fmt::Write;

use common::Tolerance;

/// JetBrains Mono, une police `ttfautohint`, a quelques contours differents entre la FreeType 2.10.4 que contient SkiaSharp et celle du systeme (2.13.3 ici).
/// Avec une FreeType 2.10.4 (`LD_LIBRARY_PATH`), ces fichiers n'ont aucun pixel different.
const TOLERANCES: &[(&str, Tolerance)] = &[
    ("instruments", Tolerance { pixels: 109, delta: 3 }),
    ("ondes", Tolerance { pixels: 8, delta: 1 }),
    ("surfaces", Tolerance { pixels: 148, delta: 31 }),
];

fn tolerance(name: &str) -> Tolerance {
    TOLERANCES
        .iter()
        .find(|(file, _)| *file == name)
        .map_or_else(common::rounding, |(_, tolerance)| *tolerance)
}

#[test]
fn every_file_is_identical_to_avalonia() {
    let ui = common::application();
    let folder = common::root().join("tests/golden");
    // `RADIO_UI_GOLDEN=boutons` ne compare que les fichiers dont le nom contient ce texte.
    let only = std::env::var("RADIO_UI_GOLDEN").unwrap_or_default();
    let mut names: Vec<String> = std::fs::read_dir(&folder)
        .unwrap()
        .filter_map(|entry| Some(entry.ok()?.file_name().to_str()?.strip_suffix(".axaml")?.to_owned()))
        .filter(|name| name.contains(&only))
        .collect();
    names.sort();
    assert!(!names.is_empty());

    let mut failures = String::new();
    for name in names {
        let mut tree = common::open(&ui, &format!("avares://Golden/{name}.axaml"));
        let layout = common::layout_differences(&tree, &folder.join(format!("{name}.layout")));
        let difference = common::image_difference(&common::draw(&mut tree), &folder.join(format!("{name}.png")));
        let allowed = tolerance(&name);
        println!(
            "{name} : {} pixels, {} differents (ecart {})",
            difference.total, difference.pixels, difference.delta
        );
        if !layout.is_empty() {
            let _ = writeln!(failures, "{name} : mise en page differente\n{layout}");
        }
        if difference.pixels > allowed.pixels || difference.delta > allowed.delta {
            let _ = writeln!(failures, "{name} : image differente {difference:?}");
        }
    }
    assert!(failures.is_empty(), "\n{failures}");
}
