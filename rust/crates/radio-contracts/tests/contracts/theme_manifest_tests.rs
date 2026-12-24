//! Le manifeste du theme (ADR-0050) ne peut pas deriver : chaque pinceau de Design/Tokens.axaml et de Design/FluentOverrides.axaml y figure, dans le
//! meme ordre, avec la meme valeur, et rien d'autre. `Every_manifest_brush_is_a_mutable_resource_of_the_application_with_its_origin_value` demande l'application
//! chargée : il se porte avec le poste.

use std::fs;
use std::path::{Path, PathBuf};

use radio_contracts::theme_manifest::{design_tokens, fluent_accents, fluent_tokens};
use radio_contracts::{ThemeColor, ThemeToken};

fn desktop() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/Client/Radio.Client.Desktop")
}

fn design(file: &str) -> String {
    fs::read_to_string(desktop().join("Design").join(file)).unwrap()
}

/// Ce qui suit chaque `start`, jusqu'à `end`.
fn between<'a>(text: &'a str, start: &'a str, end: &'a str) -> impl Iterator<Item = &'a str> {
    text.split(start).skip(1).map(move |rest| rest.split_once(end).unwrap().0)
}

/// Les couleurs d'un dictionnaire : clé et valeur, dans l'ordre du fichier.
fn colors(xaml: &str) -> Vec<(&str, &str)> {
    between(xaml, "<Color x:Key=\"", "</Color>")
        .map(|c| c.split_once("\">").unwrap())
        .collect()
}

/// Les pinceaux d'un dictionnaire, dans l'ordre du fichier : cle et couleur (les `{StaticResource Color.X}` resolues).
fn brushes(xaml: &str) -> Vec<(&str, &str)> {
    let colors = colors(xaml);
    between(xaml, "<SolidColorBrush x:Key=\"", ">")
        .map(|b| {
            let (key, rest) = b.split_once("\" Color=\"").unwrap();
            let value = rest.split_once('"').unwrap().0;
            let named = value.strip_prefix("{StaticResource ").and_then(|v| v.strip_suffix('}'));
            // Le nom de couleur d'Avalonia.
            let value = if value == "Transparent" { "#00FFFFFF" } else { value };
            (key, named.map_or(value, |n| colors.iter().find(|(k, _)| *k == n).unwrap().1))
        })
        .collect()
}

#[track_caller]
fn should_match(actual: &[(&str, &str)], manifest: &[ThemeToken]) {
    let keys = |list: Vec<&str>| list.join("\n");
    assert_eq!(
        keys(actual.iter().map(|a| a.0).collect()),
        keys(manifest.iter().map(|t| t.key.as_str()).collect()),
        "le manifeste suit le fichier, clé pour clé et dans l'ordre"
    );
    for ((key, value), token) in actual.iter().zip(manifest) {
        assert_eq!(
            ThemeColor::parse(value).unwrap(),
            ThemeColor::parse(&token.origin).unwrap(),
            "valeur d'origine de {key}"
        );
    }
}

#[test]
fn tokens_file_and_manifest_are_the_same_list() {
    let xaml = design("Tokens.axaml");
    let brushes = brushes(&xaml);
    assert_eq!(
        brushes.len(),
        78,
        "les 72 pinceaux du système de design et les 6 de l'accent, sortis des styles pour suivre le thème"
    );
    should_match(&brushes, design_tokens());
}

#[test]
fn fluent_overrides_file_and_manifest_are_the_same_list() {
    let xaml = design("FluentOverrides.axaml");
    let brushes = brushes(&xaml);
    assert_eq!(brushes.len(), 14);
    should_match(&brushes, fluent_tokens());
    should_match(&colors(&xaml), fluent_accents());
}

#[test]
fn views_never_copy_a_color_token_a_copy_would_not_follow_the_theme() {
    fn views(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if name != "bin" && name != "obj" {
                    views(&path, found);
                }
            } else if name.ends_with(".axaml") && !name.ends_with("Tokens.axaml") {
                found.push(path);
            }
        }
    }
    let mut files = Vec::new();
    views(&desktop(), &mut files);
    assert!(!files.is_empty());
    files.retain(|f| fs::read_to_string(f).unwrap().contains("{StaticResource Color."));
    assert!(
        files.is_empty(),
        "un pinceau refait à partir d'un Color.* ne change pas de couleur à chaud : alias du Brush.* à la place : {files:?}"
    );
}
