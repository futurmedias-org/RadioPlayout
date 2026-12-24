//! Porté de `ThemeGuard.cs`.
//!
//! Le garde-fou des themes (ADR-0050), applique par le poste : une palette composee a partir d'une description ou lue dans un fichier de reglages est
//! une donnee non fiable. Seules les cles `ThemeTokenKind::Proposed` sont lues (une cle inconnue ou fixe est ignoree), une couleur doit etre
//! « #RRGGBB » ou « #AARRGGBB » et devient opaque, tous les contrastes de `theme_manifest::contrast_rules` sont tenus. ON AIR et les
//! erreurs gardent le rouge pour eux : accent et fonds n'y entrent pas. `repair` corrige et le dit ; `validate` ne corrige rien
//! (theme enregistre relu au demarrage : illisible = thème d'origine).

use indexmap::{IndexMap, IndexSet};

use crate::theme_manifest::{ThemeContrastRule, ThemeDerivation, ThemeToken, ThemeTokenKind};
use crate::{record, text, theme_manifest};

/// Une couleur 8 bits par canal, sans dependance a une bibliotheque graphique (le serveur n'en a pas).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ThemeColor {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl ThemeColor {
    pub const WHITE: ThemeColor = ThemeColor::new(255, 255, 255, 255);

    /// Canaux dans l'ordre alpha, rouge, vert, bleu.
    pub const fn new(a: u8, r: u8, g: u8, b: u8) -> Self {
        Self { a, r, g, b }
    }

    /// « #RRGGBB » ou « #AARRGGBB », rien d'autre.
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text
            .trim()
            .strip_prefix('#')
            .filter(|h| matches!(h.len(), 6 | 8) && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let value = u32::from_str_radix(hex, 16).ok()?;
        let [a, r, g, b] = value.to_be_bytes();
        Some(Self::new(if hex.len() == 6 { 255 } else { a }, r, g, b))
    }

    pub fn is_opaque(self) -> bool {
        self.a == 255
    }

    pub fn with_alpha(self, alpha: u8) -> Self {
        Self { a: alpha, ..self }
    }

    /// Luminance relative (WCAG 2.x), alpha ignore.
    pub fn luminance(self) -> f64 {
        fn linear(c: u8) -> f64 {
            let v = f64::from(c) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        }
        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }

    /// Rapport de contraste WCAG, de 1 a 21.
    pub fn contrast(a: Self, b: Self) -> f64 {
        let (la, lb) = (a.luminance(), b.luminance());
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    fn channel(v: f64) -> u8 {
        v.round_ties_even().clamp(0.0, 255.0) as u8
    }

    /// Melange vers `other` : 0 = cette couleur, 1 = l'autre (canaux et opacite).
    pub fn mix(self, other: Self, amount: f64) -> Self {
        let t = amount.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| Self::channel(f64::from(a) + f64::from(i32::from(b) - i32::from(a)) * t);
        Self::new(
            mix(self.a, other.a),
            mix(self.r, other.r),
            mix(self.g, other.g),
            mix(self.b, other.b),
        )
    }

    /// Canaux multiplies par `factor` : la teinte reste, la couleur s'assombrit.
    pub fn scaled(self, factor: f64) -> Self {
        let scale = |c: u8| Self::channel(f64::from(c) * factor);
        Self::new(self.a, scale(self.r), scale(self.g), scale(self.b))
    }

    /// Teinte (0 a 360), saturation et clarte (0 a 1), au sens de HSL.
    pub fn to_hsl(self) -> (f64, f64, f64) {
        let (r, g, b) = (f64::from(self.r) / 255.0, f64::from(self.g) / 255.0, f64::from(self.b) / 255.0);
        let (max, min) = (r.max(g.max(b)), r.min(g.min(b)));
        let d = max - min;
        let l = (max + min) / 2.0;
        if d < 1e-9 {
            return (0.0, 0.0, l);
        }
        let s = d / (1.0 - (2.0 * l - 1.0).abs());
        let h = if max == r {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h * 60.0, s, l)
    }

    /// Couleur d'une teinte (en degrés), d'une saturation et d'une clarté (0 à 1).
    pub fn from_hsl(hue: f64, saturation: f64, lightness: f64, alpha: u8) -> Self {
        let h = ((hue % 360.0) + 360.0) % 360.0 / 60.0;
        let (s, l) = (saturation.clamp(0.0, 1.0), lightness.clamp(0.0, 1.0));
        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let x = c * (1.0 - (h % 2.0 - 1.0).abs());
        let m = l - c / 2.0;
        let (r, g, b) = match h {
            h if h < 1.0 => (c, x, 0.0),
            h if h < 2.0 => (x, c, 0.0),
            h if h < 3.0 => (0.0, c, x),
            h if h < 4.0 => (0.0, x, c),
            h if h < 5.0 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let channel = |v: f64| Self::channel((v + m) * 255.0);
        Self::new(alpha, channel(r), channel(g), channel(b))
    }
}

/// « #AARRGGBB ».
impl std::fmt::Display for ThemeColor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}{:02X}", self.a, self.r, self.g, self.b)
    }
}

record! {
    /// Resultat du garde-fou : soit des couleurs (avec ce qui a ete corrige), soit un refus ecrit.
    pub struct ThemeGuardResult {
        pub colors: IndexMap<String, String>,
        pub corrections: Vec<String>,
        pub refusal: Option<String>,
    }
    computed { is_accepted: bool }
}

impl ThemeGuardResult {
    /// La proposition a passé le garde-fou.
    pub fn is_accepted(&self) -> bool {
        self.refusal.is_none()
    }
}

pub const MAX_DESCRIPTION_LENGTH: i32 = 300;
pub const MAX_NAME_LENGTH: i32 = 40;
/// Au-dela de cette part de couleurs absentes ou invalides, la proposition est refusee plutot que completee par le theme d'origine.
pub const MAX_MISSING_SHARE: f64 = 0.25;
/// Le rouge reserve a ON AIR et aux erreurs (#FF4A4A a 0°, #FF5C8A a 343°), en degres de teinte.
const RED_BAND_START: f64 = 325.0;
const RED_BAND_END: f64 = 20.0;
/// Ou va une teinte sortie de la bande : un peu au-dela du bord le plus proche (l'arrondi ne l'y ramene pas).
const RED_BAND_EXIT_LOW: f64 = 318.0;
const RED_BAND_EXIT_HIGH: f64 = 26.0;
/// Saturation au-dessus de laquelle un accent se lit comme une couleur, et plafond d'un fond dans la bande rouge.
const ACCENT_SATURATION: f64 = 0.25;
const SURFACE_SATURATION_CHECK: f64 = 0.36;
const SURFACE_SATURATION_CAP: f64 = 0.30;
/// Sous cette clarte, un fond est du noir : sa teinte ne se lit pas, et l'arrondi rend sa saturation sans signification.
const SURFACE_HUE_VISIBLE_FROM: f64 = 0.04;
/// Marges de `validate` sur `repair` : l'arrondi d'une couleur assombrie peut deplacer sa teinte ou sa saturation d'un rien.
const VALIDATE_HUE_MARGIN: f64 = 3.0;
const VALIDATE_SATURATION_MARGIN: f64 = 0.15;

type Colors = IndexMap<&'static str, ThemeColor>;

fn in_red_band(hue: f64, margin: f64) -> bool {
    hue >= RED_BAND_START + margin || hue < RED_BAND_END - margin
}

fn surface_keys() -> impl Iterator<Item = &'static str> {
    theme_manifest::proposed()
        .iter()
        .filter(|t| t.group == theme_manifest::GROUP_SURFACES)
        .map(|t| t.key.as_str())
}

/// Palette complete du theme d'origine : toutes les cles du manifeste, valeurs d'origine.
pub fn origin_palette() -> IndexMap<String, String> {
    theme_manifest::all().iter().map(|t| (t.key.clone(), t.origin.clone())).collect()
}

/// Description nettoyee, ou null si elle est vide ou trop longue.
pub fn clean_description(description: Option<&str>) -> Option<&str> {
    description
        .map(str::trim)
        .filter(|t| !t.is_empty() && text::len(t) <= MAX_DESCRIPTION_LENGTH as usize)
}

/// Texte rendu sur une ligne, sans caractere de controle, borne ; null s'il ne reste rien.
pub fn clean_text(text: Option<&str>, max_length: usize) -> Option<String> {
    let line: String = text?.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let kept = crate::text::truncate(line.trim(), max_length).trim_end();
    (!kept.is_empty()).then(|| kept.to_owned())
}

/// Les couleurs proposees lues telles quelles : jetons proposes seulement, valeurs valides seulement ; les jetons absents ou invalides a cote.
fn read(proposed: Option<&IndexMap<String, String>>) -> (Colors, Vec<&'static ThemeToken>) {
    let mut colors = Colors::new();
    let mut missing = Vec::new();
    for token in theme_manifest::proposed() {
        match proposed.and_then(|p| p.get(&token.key)).and_then(|t| ThemeColor::parse(t)) {
            Some(color) => {
                colors.insert(&token.key, color);
            }
            None => missing.push(token),
        }
    }
    (colors, missing)
}

fn refusal_for(missing: usize) -> Option<String> {
    let total = theme_manifest::proposed().len();
    (missing as f64 > total as f64 * MAX_MISSING_SHARE)
        .then(|| format!("Proposition incomplète : {missing} couleurs sur {total} sont absentes ou invalides. Relancez la demande."))
}

fn origin(key: &str) -> ThemeColor {
    theme_manifest::find(key)
        .and_then(|t| ThemeColor::parse(&t.origin))
        .unwrap_or_default()
}

/// Couleur d'un jeton dans une palette en cours : valeur de `colors` pour un jeton propose, valeur d'origine pour un jeton fixe, calcul
/// pour un jeton derive.
fn resolve(key_or_color: &str, colors: &Colors) -> ThemeColor {
    if key_or_color.starts_with('#') {
        return ThemeColor::parse(key_or_color).unwrap_or_default();
    }
    let Some(token) = theme_manifest::find(key_or_color) else {
        return ThemeColor::default();
    };
    match (token.kind, &token.derivation) {
        (ThemeTokenKind::Proposed, _) => colors.get(token.key.as_str()).copied().unwrap_or_else(|| origin(&token.key)),
        (ThemeTokenKind::Derived, Some(d)) => compute(d, colors),
        _ => origin(&token.key),
    }
}

fn compute(d: &ThemeDerivation, colors: &Colors) -> ThemeColor {
    let source = resolve(&d.source, colors);
    let color = d
        .towards
        .as_deref()
        .map_or(source, |towards| source.mix(resolve(towards, colors), d.amount));
    d.alpha.map_or(color, |alpha| color.with_alpha(alpha))
}

/// Palette complete a appliquer (toutes les cles du manifeste) a partir des seules valeurs proposees : les jetons fixes gardent leur valeur d'origine,
/// les derives sont calcules, un jeton propose absent reprend la valeur d'origine.
pub fn expand(colors: &IndexMap<String, String>) -> IndexMap<String, String> {
    let (parsed, _) = read(Some(colors));
    theme_manifest::all()
        .iter()
        .map(|t| (t.key.clone(), resolve(&t.key, &parsed).to_string()))
        .collect()
}

/// Raisons pour lesquelles un theme enregistre ne peut pas s'appliquer tel quel ; vide = lisible. Ne corrige rien.
pub fn validate(colors: Option<&IndexMap<String, String>>) -> Vec<String> {
    let (parsed, missing) = read(colors);
    if let Some(refusal) = refusal_for(missing.len()) {
        return vec![refusal];
    }
    let mut problems: Vec<String> = parsed
        .iter()
        .filter(|(_, c)| !c.is_opaque())
        .map(|(key, _)| format!("{} : couleur transparente", role(key)))
        .collect();
    problems.extend(contrast_problems(&parsed));
    for key in theme_manifest::ACCENT_TOKENS {
        let (h, s, _) = resolve(key, &parsed).to_hsl();
        if s >= ACCENT_SATURATION + VALIDATE_SATURATION_MARGIN && in_red_band(h, VALIDATE_HUE_MARGIN) {
            problems.push(format!("{} : le rouge est réservé à ON AIR et aux erreurs", role(key)));
        }
    }
    for key in surface_keys() {
        let (h, s, l) = resolve(key, &parsed).to_hsl();
        if l >= SURFACE_HUE_VISIBLE_FROM && s > SURFACE_SATURATION_CHECK + VALIDATE_SATURATION_MARGIN && in_red_band(h, VALIDATE_HUE_MARGIN)
        {
            problems.push(format!("{} : fond trop rouge, ON AIR ne se détacherait plus", role(key)));
        }
    }
    problems
}

fn contrast_problems(colors: &Colors) -> impl Iterator<Item = String> {
    theme_manifest::contrast_rules().iter().filter_map(|rule| {
        let contrast = ThemeColor::contrast(resolve(&rule.foreground, colors), resolve(&rule.background, colors));
        // La culture du poste est française : une virgule.
        let [contrast_text, minimum] = [contrast, rule.minimum].map(|v| text::fixed(v, 1).replace('.', ","));
        (contrast < rule.minimum).then(|| {
            format!(
                "{} sur {} : contraste {contrast_text}:1, il faut {minimum}:1",
                role(&rule.foreground),
                role(&rule.background)
            )
        })
    })
}

fn role(key: &str) -> &str {
    theme_manifest::find(key).map_or(key, |t| &t.role)
}

/// Rend une proposition lisible, ou la refuse avec une raison ecrite : couleurs invalides ou absentes (au-dela de `MAX_MISSING_SHARE` : refus,
/// sinon valeur d'origine), transparence retiree, accent et fonds sortis du rouge, fonds assombris ensemble (les couches gardent leur ecart) pour que
/// les couleurs d'antenne restent lisibles, texte eclairci puis fond assombri jusqu'au contraste exige. Rejouee sur son resultat, elle ne change plus rien.
pub fn repair(proposed: Option<&IndexMap<String, String>>) -> ThemeGuardResult {
    let refuse = |refusal: String| ThemeGuardResult {
        refusal: Some(refusal),
        ..Default::default()
    };
    let (mut colors, missing) = read(proposed);
    if let Some(refusal) = refusal_for(missing.len()) {
        return refuse(refusal);
    }
    let mut corrections = Vec::new();
    if !missing.is_empty() {
        let roles: Vec<&str> = missing.iter().map(|t| t.role.as_str()).collect();
        corrections.push(format!(
            "Couleurs absentes ou invalides reprises du thème d'origine : {}.",
            roles.join(", ")
        ));
    }
    for token in missing {
        colors.insert(&token.key, origin(&token.key));
    }

    if colors.values().any(|c| !c.is_opaque()) {
        colors.values_mut().for_each(|c| *c = c.with_alpha(255));
        corrections.push("Transparence retirée : les couleurs du thème sont opaques.".to_owned());
    }

    leave_red(&mut colors, &mut corrections);
    darken_surfaces_for_air(&mut colors, &mut corrections);
    tighten_contrasts(&mut colors, &mut corrections);

    if let Some(problem) = contrast_problems(&colors).next() {
        return refuse(format!("Thème illisible, refusé : {problem}."));
    }
    ThemeGuardResult {
        colors: colors.iter().map(|(key, c)| ((*key).to_owned(), c.to_string())).collect(),
        corrections,
        refusal: None,
    }
}

/// L'accent quitte la bande rouge (teinte seule) ; un fond dans la bande perd de sa saturation.
fn leave_red(colors: &mut Colors, corrections: &mut Vec<String>) {
    let (mut accent, mut surface) = (false, false);
    for key in theme_manifest::ACCENT_TOKENS {
        let (h, s, l) = colors[key].to_hsl();
        if s < ACCENT_SATURATION || !in_red_band(h, 0.0) {
            continue;
        }
        let exit = if (RED_BAND_START..340.0).contains(&h) {
            RED_BAND_EXIT_LOW
        } else {
            RED_BAND_EXIT_HIGH
        };
        colors[key] = ThemeColor::from_hsl(exit, s, l, 255);
        accent = true;
    }
    for key in surface_keys() {
        let (h, s, l) = colors[key].to_hsl();
        if l < SURFACE_HUE_VISIBLE_FROM || s <= SURFACE_SATURATION_CHECK || !in_red_band(h, 0.0) {
            continue;
        }
        colors[key] = ThemeColor::from_hsl(h, SURFACE_SATURATION_CAP, l, 255);
        surface = true;
    }
    if accent {
        corrections.push("Accent déplacé hors du rouge : le rouge reste réservé à ON AIR et aux erreurs.".to_owned());
    }
    if surface {
        corrections.push("Fonds moins rouges : ON AIR doit se détacher du fond.".to_owned());
    }
}

/// La regle n'est pas tenue par ces couleurs ; son fond est un jeton propose.
fn is_short(rule: &ThemeContrastRule, colors: &Colors) -> bool {
    ThemeColor::contrast(resolve(&rule.foreground, colors), colors[rule.background.as_str()]) < rule.minimum
}

fn kind_of(key: &str) -> Option<ThemeTokenKind> {
    theme_manifest::find(key).map(|t| t.kind)
}

/// Tant qu'une couleur fixe (ON AIR, modes, natures) n'est pas lisible sur un fond : tous les fonds s'assombrissent du meme facteur, les couches gardent leur ecart.
fn darken_surfaces_for_air(colors: &mut Colors, corrections: &mut Vec<String>) {
    let on_surface =
        |r: &&ThemeContrastRule| kind_of(&r.foreground) == Some(ThemeTokenKind::Fixed) && surface_keys().any(|k| k == r.background);
    let rules: Vec<&ThemeContrastRule> = theme_manifest::contrast_rules().iter().filter(on_surface).collect();
    let violated = |colors: &Colors| rules.iter().any(|r| is_short(r, colors));
    if !violated(colors) {
        return;
    }
    // Toujours depuis la couleur de depart : des arrondis cumules teinteraient les fonds sombres.
    let start: Vec<(&'static str, ThemeColor)> = surface_keys().map(|k| (k, colors[k])).collect();
    for step in 1..=150 {
        if !violated(colors) {
            break;
        }
        for (key, color) in &start {
            colors[*key] = color.scaled(0.97_f64.powf(f64::from(step)));
        }
    }
    corrections.push(
        "Fonds assombris : ON AIR, les modes et les états d'antenne doivent rester lisibles (le poste reste un thème sombre).".to_owned(),
    );
}

/// Pour chaque regle sur des jetons proposes : le trait s'eclaircit vers le blanc ; s'il ne suffit pas (ou s'il est fixe), le fond s'assombrit.
fn tighten_contrasts(colors: &mut Colors, corrections: &mut Vec<String>) {
    let mut lightened: IndexSet<&str> = IndexSet::new();
    let mut darkened: IndexSet<&str> = IndexSet::new();
    for rule in theme_manifest::contrast_rules() {
        let (foreground, background) = (rule.foreground.as_str(), rule.background.as_str());
        if kind_of(background) != Some(ThemeTokenKind::Proposed) || !is_short(rule, colors) {
            continue;
        }
        if kind_of(foreground) == Some(ThemeTokenKind::Proposed) {
            let start = colors[foreground];
            for step in 1..=20 {
                if !is_short(rule, colors) {
                    break;
                }
                colors[foreground] = start.mix(ThemeColor::WHITE, f64::from(step) / 20.0);
            }
            lightened.insert(foreground);
        }
        if !is_short(rule, colors) {
            continue;
        }
        let start = colors[background];
        for step in 1..=150 {
            if !is_short(rule, colors) {
                break;
            }
            colors[background] = start.scaled(0.97_f64.powf(f64::from(step)));
        }
        darkened.insert(background);
    }
    let roles = |keys: &IndexSet<&str>| keys.iter().map(|k| role(k)).collect::<Vec<_>>().join(", ");
    if !lightened.is_empty() {
        corrections.push(format!("Éclairci pour rester lisible : {}.", roles(&lightened)));
    }
    if !darkened.is_empty() {
        corrections.push(format!("Assombri pour rester lisible : {}.", roles(&darkened)));
    }
}
