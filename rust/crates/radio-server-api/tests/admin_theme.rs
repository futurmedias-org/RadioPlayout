//! Porte de `Admin/AdminThemeTests.cs` : lisibilite des deux themes, et les regles des modeles de pages.

use std::collections::BTreeMap;
use std::path::Path;

use regex::Regex;

type Colors = BTreeMap<String, String>;

fn css() -> String {
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../src/Server/Radio.Server.Api/Admin/Assets/admin.css"
    );
    std::fs::read_to_string(file).unwrap()
}

fn colors(css: &str, selector: &str) -> Colors {
    let block = css.split_once(selector).expect(selector).1.split('}').next().unwrap();
    let color = Regex::new(r"--([a-z0-9-]+):\s*(#[0-9A-Fa-f]{6,8})").unwrap();
    color.captures_iter(block).map(|c| (c[1].to_owned(), c[2].to_owned())).collect()
}

fn themes() -> [(&'static str, Colors); 2] {
    let css = css();
    [
        ("clair", colors(&css, ":root {")),
        ("sombre", colors(&css, ":root[data-theme=\"dark\"] {")),
    ]
}

fn parse(hex: &str) -> [f64; 4] {
    let part = |i: usize| f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap()) / 255.0;
    [part(1), part(3), part(5), if hex.len() == 9 { part(7) } else { 1.0 }]
}

/// Teinte translucide posee sur une surface opaque.
fn over(top: &str, under: &str) -> String {
    let (t, u) = (parse(top), parse(under));
    let mix = |i: usize| ((t[i] * t[3] + u[i] * (1.0 - t[3])) * 255.0).round() as u8;
    format!("#{:02X}{:02X}{:02X}", mix(0), mix(1), mix(2))
}

fn luminance(hex: &str) -> f64 {
    let color = parse(hex);
    let linear = |c: f64| if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    0.2126 * linear(color[0]) + 0.7152 * linear(color[1]) + 0.0722 * linear(color[2])
}

#[track_caller]
fn contrast(a: &str, b: &str, least: f64, what: &str) {
    let (a, b) = (luminance(a), luminance(b));
    let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
    assert!(contrast >= least, "{what} : {contrast:.2}");
}

#[test]
fn dark_tokens_are_the_same_for_the_system_preference_and_the_forced_theme() {
    let system = colors(&css(), ":root:not([data-theme=\"light\"]) {");
    let [(_, light), (_, dark)] = themes();
    assert!(!system.is_empty());
    assert_eq!(system, dark);
    assert!(light.keys().eq(dark.keys()));
}

#[test]
fn text_reaches_aa_on_every_surface() {
    for (theme, t) in themes() {
        for surface in ["page", "rail", "panel", "panel-head", "sunken", "field", "hover", "selected"] {
            for text in ["text", "text-2", "muted"] {
                contrast(&t[text], &t[surface], 4.5, &format!("{theme} : {text} sur {surface}"));
            }
        }
    }
}

#[test]
fn state_colors_reach_aa_as_text_and_inside_their_tinted_pill() {
    for (theme, t) in themes() {
        for state in ["onair", "ready", "cue", "warning", "error", "info", "auto", "assist", "live"] {
            for surface in ["page", "panel", "panel-head", "sunken"] {
                contrast(&t[state], &t[surface], 4.5, &format!("{theme} : {state} sur {surface}"));
            }
        }
        for state in ["ready", "cue", "warning", "info", "auto", "assist", "live"] {
            for surface in ["panel", "panel-head", "selected", "hover"] {
                let pill = over(&t[&format!("{state}-soft")], &t[surface]);
                contrast(&t[state], &pill, 4.5, &format!("{theme} : {state} dans sa pastille sur {surface}"));
            }
        }
        for surface in ["panel", "page"] {
            for (text, soft) in [
                ("text", "error-soft"),
                ("error", "error-soft"),
                ("text", "warning-soft"),
                ("text", "ready-soft"),
            ] {
                contrast(
                    &t[text],
                    &over(&t[soft], &t[surface]),
                    4.5,
                    &format!("{theme} : {text} sur bandeau {soft}"),
                );
            }
        }
    }
}

#[test]
fn solid_pills_and_buttons_reach_aa_and_focus_is_visible() {
    for (theme, t) in themes() {
        for state in ["onair", "ready", "cue", "warning", "error"] {
            contrast(
                &t[&format!("{state}-on")],
                &t[&format!("{state}-fill")],
                4.5,
                &format!("{theme} : {state}"),
            );
        }
        for surface in ["page", "panel", "rail"] {
            contrast(&t["focus"], &t[surface], 3.0, &format!("{theme} : anneau de focus sur {surface}"));
        }
        contrast(&t["hair-strong"], &t["field"], 1.8, &format!("{theme} : bord d'un champ"));
    }
}

#[test]
fn the_bridge_keys_are_readable_lit_or_not() {
    let b = colors(&css(), ".bridge {");
    for key in ["key", "key-top"] {
        for text in ["key-text", "key-state"] {
            contrast(&b[text], &b[key], 4.5, &format!("{text} sur {key}"));
        }
    }
    for text in ["key-lit-text", "key-lit-state"] {
        contrast(&b[text], &b["key-lit"], 4.5, &format!("{text} sur la touche allumée"));
    }
    contrast(&b["key-text"], &b["bridge"], 4.5, "texte du pont");
    contrast(&b["focus"], &b["bridge"], 3.0, "focus du pont");
}

#[test]
fn the_style_sheet_loads_nothing_from_elsewhere() {
    let css = css();
    let address = Regex::new(r#"url\("?([^")]+)"?\)"#).unwrap();
    for found in address.captures_iter(&css) {
        assert!(!found[1].contains(':') && !found[1].starts_with("//"), "{}", &found[1]);
    }
    assert!(!css.contains("@import"));
}

/// Tout texte variable d'une page est echappe : aucun modele ne contourne l'echappement, ni ne porte de script ou de style en ligne ; chaque formulaire envoye porte
/// son jeton.
#[test]
fn templates_escape_everything_and_every_posted_form_carries_its_token() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("templates/admin");
    let (raw, script) = (
        Regex::new(r"\|\s*(safe|escape|e)\b|autoescape").unwrap(),
        Regex::new(r#"<script|<style|\sstyle="|\son[a-z]+=""#).unwrap(),
    );
    let form = Regex::new(r"(?s)<form\b[^>]*>.*?</form>").unwrap();
    let mut posted = 0;
    for file in std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()) {
        let template = std::fs::read_to_string(&file).unwrap();
        assert!(!raw.is_match(&template), "{} contourne l'échappement", file.display());
        assert!(!script.is_match(&template), "{} : script ou style en ligne", file.display());
        for form in form
            .find_iter(&template)
            .map(|f| f.as_str())
            .filter(|f| f.contains("method=\"post\""))
        {
            assert_eq!(form.matches(".token }}").count(), 1, "{} : {form}", file.display());
            posted += 1;
        }
    }
    assert!(posted > 40, "{posted}");
}
