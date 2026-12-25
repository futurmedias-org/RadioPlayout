//! Thèmes sur mesure du poste (ADR-0050). Porte de `ClientThemes.cs`. Un thème enregistré est une donnée : le fichier de réglages a pu être changé à la main.

use indexmap::IndexMap;
use radio_contracts::{DateTime, ThemeColor, record, theme_guard};
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};

use crate::client_config::ClientConfig;

record! {
    /// Un thème sur mesure gardé sur ce poste (ADR-0050) : les valeurs des jetons choisis ; le reste du thème se calcule à l'application.
    pub struct ThemePresetConfig {
        pub id: String,
        pub name: String,
        /// La description d'où il vient, pour s'en souvenir.
        pub description: Option<String>,
        pub created_utc: DateTime,
        pub colors: IndexMap<String, String>,
    }
}

/// Palette complète : nom du jeton de couleur → valeur.
pub type Palette = IndexMap<String, String>;

pub fn find<'a>(config: &'a ClientConfig, id: Option<&str>) -> Option<&'a ThemePresetConfig> {
    let id = id?;
    config.theme_presets.iter().find(|p| p.id == id)
}

/// Palette complète d'un thème enregistré, ou la raison écrite pour laquelle il ne s'applique pas (illisible : [`theme_guard`]).
pub fn palette(preset: &ThemePresetConfig) -> Result<Palette, String> {
    match theme_guard::validate(Some(&preset.colors)).first() {
        Some(problem) => Err(format!(
            "Le thème « {} » n'est pas lisible ({problem}) : thème d'origine.",
            preset.name
        )),
        None => Ok(theme_guard::expand(&preset.colors)),
    }
}

/// Palette du thème actif du poste. `Ok(None)` = le thème d'origine, choisi ; `Err(raison)` = le thème d'origine, parce que le thème choisi a disparu ou n'est pas lisible.
pub fn active(config: &ClientConfig) -> Result<Option<Palette>, String> {
    let Some(id) = &config.active_theme_id else {
        return Ok(None);
    };
    match find(config, Some(id)) {
        Some(preset) => palette(preset).map(Some),
        None => Err("Le thème choisi n'est plus enregistré : thème d'origine.".to_owned()),
    }
}

/// Une palette composée sur ce poste, avant d'être gardée.
#[derive(Debug, Clone, PartialEq)]
pub struct ComposedTheme {
    pub name: String,
    pub colors: Palette,
}

/// Mot d'une description, teinte et saturation.
const WORDS: [(&str, f64, f64); 19] = [
    ("nuit", 222.0, 0.45),
    ("marine", 218.0, 0.5),
    ("bleu", 214.0, 0.42),
    ("cyan", 190.0, 0.4),
    ("turquoise", 176.0, 0.38),
    ("emeraude", 155.0, 0.35),
    ("sapin", 150.0, 0.3),
    ("vert", 145.0, 0.3),
    ("jaune", 48.0, 0.3),
    ("dore", 42.0, 0.35),
    ("or", 42.0, 0.35),
    ("orange", 26.0, 0.35),
    ("rouge", 2.0, 0.35),
    ("bordeaux", 345.0, 0.3),
    ("rose", 330.0, 0.3),
    ("mauve", 285.0, 0.3),
    ("violet", 268.0, 0.35),
    ("gris", 215.0, 0.06),
    ("noir", 215.0, 0.04),
];

/// Les couleurs que [`compose`] comprend, pour les citer quand une description n'en nomme aucune.
pub const KNOWN_COLORS: &str =
    "bleu, nuit, marine, cyan, turquoise, émeraude, sapin, vert, jaune, doré, orange, rouge, bordeaux, rose, mauve, violet, gris, noir";

/// Sans accent et en minuscules.
fn fold(text: &str) -> String {
    text.nfd()
        .filter(|c| c.general_category() != GeneralCategory::NonspacingMark)
        .flat_map(|c| {
            let mut lower = c.to_lowercase();
            // `ToLowerInvariant` : un caractère pour un caractère.
            if lower.len() == 1 { lower.next() } else { Some(c) }
        })
        .collect()
}

fn named(word: &str) -> Option<(f64, f64)> {
    let color = WORDS.iter().find(|(name, ..)| {
        word.strip_prefix(name)
            .is_some_and(|ending| matches!(ending, "" | "s" | "e" | "es"))
    });
    color.map(|(_, hue, saturation)| (*hue, *saturation))
}

/// Thème composé sur ce poste, sans serveur, à partir des couleurs nommées dans une description : la première pour les fonds, celle qui suit le mot « accent » pour l'accent. La palette
/// passe par le garde-fou ([`theme_guard`]) avant de s'afficher. `None` = aucune couleur reconnue.
pub fn compose(description: &str) -> Option<ComposedTheme> {
    let folded = fold(description);
    let words: Vec<&str> = folded.split(|c: char| !is_letter(c)).filter(|w| !w.is_empty()).collect();
    let accent_at = words.iter().position(|w| w.starts_with("accent"));
    let colors: Vec<(usize, &str, (f64, f64))> = words.iter().enumerate().filter_map(|(i, w)| Some((i, *w, named(w)?))).collect();
    if colors.is_empty() {
        return None;
    }
    // « bleu nuit avec des accents orange » : ce qui précède « accent » pour les fonds, ce qui suit pour l'accent ; sans ce mot, la première et la deuxième couleur.
    let surface = colors.iter().find(|(i, ..)| accent_at.is_none_or(|at| *i < at));
    let accent = colors.iter().find(|(i, word, _)| match accent_at {
        Some(at) => *i > at,
        None => surface.is_none_or(|(_, first, _)| word != first),
    });
    let (hue, saturation) = surface.map_or((222.0, 0.3), |(.., color)| *color);
    let accent_hue = accent.map_or((hue + 180.0) % 360.0, |(.., (hue, _))| *hue);

    let color = |hue: f64, saturation: f64, lightness: f64| ThemeColor::from_hsl(hue, saturation, lightness, 255).to_string();
    let surface_at = |lightness| color(hue, saturation, lightness);
    let text_at = |lightness| color(hue, saturation.min(0.2), lightness);
    let accent_with = |saturation, lightness| color(accent_hue, saturation, lightness);
    let palette = [
        ("Brush.Bg", surface_at(0.05)),
        ("Brush.Layer1", surface_at(0.08)),
        ("Brush.Layer2", surface_at(0.105)),
        ("Brush.Layer3", surface_at(0.135)),
        ("Brush.Layer4", surface_at(0.17)),
        ("Brush.Layer5", surface_at(0.215)),
        ("Brush.Hairline", surface_at(0.15)),
        ("Brush.Hairline.Strong", surface_at(0.2)),
        ("Brush.Text.Primary", text_at(0.95)),
        ("Brush.Text.Secondary", text_at(0.76)),
        ("Brush.Text.Muted", text_at(0.6)),
        ("Brush.Text.Disabled", text_at(0.36)),
        ("Brush.Cue", accent_with(1.0, 0.62)),
        ("Brush.Cue.Fill", accent_with(0.95, 0.36)),
        ("Brush.Info", accent_with(0.7, 0.72)),
        ("Brush.Focus", accent_with(1.0, 0.72)),
        ("Brush.Selection", accent_with(0.35, 0.16)),
        ("Brush.Selection.Border", accent_with(0.45, 0.38)),
        ("Brush.Hover", surface_at(0.125)),
    ];
    let names: Vec<&str> = [surface, accent].into_iter().flatten().map(|(_, word, _)| *word).collect();
    Some(ComposedTheme {
        name: format!("Thème {}", names.join(" et ")),
        colors: palette.into_iter().map(|(token, value)| (token.to_owned(), value)).collect(),
    })
}

/// `char.IsLetter`.
fn is_letter(c: char) -> bool {
    c.general_category_group() == GeneralCategoryGroup::Letter
}
