//! Tous les fichiers AXAML du poste se lisent, et les cas de syntaxe qu'ils utilisent sont compris.

use std::path::{Path, PathBuf};

use radio_ui::xaml::{self, MarkupValue, XamlNode, XamlValue};

fn client() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/Client/Radio.Client.Desktop")
}

fn files(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if !path.ends_with("bin") && !path.ends_with("obj") {
                files(&path, found);
            }
        } else if path.extension().is_some_and(|e| e == "axaml") {
            found.push(path);
        }
    }
}

#[test]
fn every_axaml_file_of_the_client_is_read() {
    let mut found = Vec::new();
    files(&client(), &mut found);
    assert!(found.len() >= 40, "{} fichiers seulement", found.len());
    for file in found {
        let source = std::fs::read_to_string(&file).unwrap();
        if let Err(error) = xaml::parse(&source) {
            panic!("{} : {error}", file.display());
        }
    }
}

fn markup(value: &str) -> xaml::MarkupExtension {
    let source = format!(r#"<A V="{value}" />"#);
    match xaml::parse(&source).unwrap().attribute("V").unwrap() {
        XamlValue::Markup(extension) => extension.clone(),
        XamlValue::Text(text) => panic!("texte : {text}"),
    }
}

fn text(value: &str) -> MarkupValue {
    MarkupValue::Text(value.to_owned())
}

#[test]
fn binding_with_a_converter_and_a_fallback() {
    let binding = markup("{Binding Deck.Titre, Converter={x:Static c:Convertisseurs.Majuscules}, FallbackValue=''}");
    assert_eq!(binding.name, "Binding");
    assert_eq!(binding.positional, [text("Deck.Titre")]);
    assert_eq!(binding.argument("FallbackValue"), Some(&text("")));
    let Some(MarkupValue::Markup(converter)) = binding.argument("Converter") else {
        panic!("convertisseur attendu")
    };
    assert_eq!(
        (converter.name.as_str(), &converter.positional[..]),
        ("x:Static", &[text("c:Convertisseurs.Majuscules")][..])
    );
}

#[test]
fn binding_to_a_parent_keeps_its_cast() {
    let binding = markup("{Binding $parent[local:GridPage].((prog:GridPageViewModel)DataContext).Paint, FallbackValue={x:Null}}");
    assert_eq!(
        binding.positional,
        [text("$parent[local:GridPage].((prog:GridPageViewModel)DataContext).Paint")]
    );
}

#[test]
fn string_formats_keep_their_braces() {
    assert_eq!(
        markup("{Binding Duree, StringFormat='durée {0}'}").argument("StringFormat"),
        Some(&text("durée {0}"))
    );
    assert_eq!(
        markup("{Binding Niveau, StringFormat={}{0:0.0}}").argument("StringFormat"),
        Some(&text("{0:0.0}"))
    );
}

#[test]
fn escaped_braces_are_plain_text() {
    let object = xaml::parse(r#"<A V="{}{0} titres" />"#).unwrap();
    assert_eq!(object.attribute("V"), Some(&XamlValue::Text("{0} titres".to_owned())));
}

#[test]
fn an_unclosed_extension_names_its_line() {
    let error = xaml::parse("<A>\n  <B V=\"{Binding Titre\" />\n</A>").unwrap_err();
    assert_eq!(error.to_string(), "ligne 2 : accolade fermante attendue dans « {Binding Titre »");
}

#[test]
fn property_elements_are_separated_from_the_content() {
    let object = xaml::parse(r#"<Button xmlns="n"><Button.Flyout><Menu /></Button.Flyout>Ajouter</Button>"#).unwrap();
    assert_eq!(object.properties.len(), 1);
    assert_eq!(
        (object.properties[0].name.owner.as_deref(), object.properties[0].name.local.as_str()),
        (Some("Button"), "Flyout")
    );
    assert_eq!(object.content, [XamlNode::Text("Ajouter".to_owned())]);
}

#[test]
fn blanks_are_collapsed_but_not_the_no_break_space() {
    let object = xaml::parse("<T>\n  Prochaine   heure\n  fixe\u{a0}:\n</T>").unwrap();
    assert_eq!(object.content, [XamlNode::Text("Prochaine heure fixe\u{a0}:".to_owned())]);
}
