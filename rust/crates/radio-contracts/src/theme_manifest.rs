//! Porté de `ThemeManifest.cs`.
//!
//! Le fichier unique qui decrit tous les elements du theme du poste (ADR-0050) : qui compose un theme choisit les valeurs de la partie
//! `proposed`, le reste se calcule. Un test du poste (ThemeManifestTests) verifie que la
//! liste correspond, cle pour cle et valeur pour valeur, aux pinceaux de Design/Tokens.axaml et Design/FluentOverrides.axaml : elle ne peut pas
//! deriver. Ajouter un pinceau au poste sans l'ajouter ici fait echouer ce test.
//! Sens des couleurs d'antenne : ON AIR, PRET, AVERTISSEMENT, ERREUR, les modes (AUTO, ASSIST, LIVE), les natures d'elements, les vumetres et les
//! repaires des formes d'onde sont `ThemeTokenKind::Fixed` : aucun theme ne les change, et les fonds s'assombrissent s'il le faut
//! pour qu'ils restent lisibles (`theme_guard`).

use std::collections::HashMap;
use std::sync::LazyLock;

use indexmap::IndexMap;

use crate::{record, wire_enum};

wire_enum! {
    /// Qui decide de la couleur d'un jeton (ADR-0050).
    pub enum ThemeTokenKind {
        /// Choisie par qui compose le theme.
        Proposed = 0,
        /// Calculee a partir d'autres jetons : qui compose le theme n'a pas a s'en soucier.
        Derived = 1,
        /// Jamais changee : le sens des couleurs d'antenne et des natures d'elements ne depend d'aucun theme.
        Fixed = 2,
    }
}

record! {
    /// Calcul d'un jeton `ThemeTokenKind::Derived` : la couleur de `source`, melangee a `towards` (une cle ou une
    /// couleur « #RRGGBB ») a raison de `amount` (0 = la source, 1 = la cible), puis avec l'opacite `alpha` si elle est donnee.
    pub struct ThemeDerivation {
        pub source: String,
        pub towards: Option<String>,
        pub amount: f64,
        pub alpha: Option<u8>,
    }
}

record! {
    /// Un element du theme : cle de la ressource dans le poste, role en quelques mots, valeur d'origine « #AARRGGBB », groupe, nature.
    pub struct ThemeToken {
        pub key: String,
        pub role: String,
        pub origin: String,
        pub group: String,
        pub kind: ThemeTokenKind,
        pub derivation: Option<ThemeDerivation>,
    }
}

record! {
    /// Contraste minimal exige entre un texte (ou un trait) et son fond ; les deux couleurs sont opaques.
    pub struct ThemeContrastRule {
        pub foreground: String,
        pub background: String,
        pub minimum: f64,
    }
}

pub const GROUP_SURFACES: &str = "surfaces";
pub const GROUP_TEXT: &str = "texte";
pub const GROUP_ACCENT: &str = "accent";
pub const GROUP_AIR: &str = "antenne";
pub const GROUP_MODES: &str = "modes";
pub const GROUP_TYPES: &str = "natures";
pub const GROUP_METERS: &str = "vumetres et formes d'onde";
pub const GROUP_CONTROLS: &str = "controles standard";
/// Fonds du texte courant : aucun texte de l'interface n'est pose plus clair sans etre verifie a part.
pub const TEXT_SURFACES: &[&str] = &["Brush.Bg", "Brush.Layer1", "Brush.Layer2", "Brush.Layer3"];
/// Jetons colores dont la teinte ne peut pas etre confondue avec ON AIR et les erreurs (`theme_guard`).
pub const ACCENT_TOKENS: &[&str] = &[
    "Brush.Cue",
    "Brush.Cue.Fill",
    "Brush.Info",
    "Brush.Focus",
    "Brush.Selection",
    "Brush.Selection.Border",
];

fn token(key: &str, role: &str, origin: &str, group: &str, kind: ThemeTokenKind, derivation: Option<ThemeDerivation>) -> ThemeToken {
    ThemeToken {
        key: key.to_owned(),
        role: role.to_owned(),
        origin: origin.to_owned(),
        group: group.to_owned(),
        kind,
        derivation,
    }
}

fn p(key: &str, role: &str, origin: &str, group: &str) -> ThemeToken {
    token(key, role, origin, group, ThemeTokenKind::Proposed, None)
}

fn f(key: &str, role: &str, origin: &str, group: &str) -> ThemeToken {
    token(key, role, origin, group, ThemeTokenKind::Fixed, None)
}

fn derived(key: &str, role: &str, origin: &str, group: &str, derivation: ThemeDerivation) -> ThemeToken {
    token(key, role, origin, group, ThemeTokenKind::Derived, Some(derivation))
}

fn same(key: &str, role: &str, origin: &str, group: &str, source: &str) -> ThemeToken {
    derived(
        key,
        role,
        origin,
        group,
        ThemeDerivation {
            source: source.to_owned(),
            ..Default::default()
        },
    )
}

fn mix(key: &str, role: &str, origin: &str, group: &str, source: &str, towards: &str, amount: f64) -> ThemeToken {
    derived(
        key,
        role,
        origin,
        group,
        ThemeDerivation {
            source: source.to_owned(),
            towards: Some(towards.to_owned()),
            amount,
            alpha: None,
        },
    )
}

fn alpha(key: &str, role: &str, origin: &str, group: &str, source: &str, alpha: u8) -> ThemeToken {
    derived(
        key,
        role,
        origin,
        group,
        ThemeDerivation {
            source: source.to_owned(),
            alpha: Some(alpha),
            ..Default::default()
        },
    )
}

/// Les pinceaux de Design/Tokens.axaml, dans l'ordre du fichier.
pub fn design_tokens() -> &'static [ThemeToken] {
    static TOKENS: LazyLock<Vec<ThemeToken>> = LazyLock::new(|| {
        vec![
            p("Brush.Bg", "fond de la fenêtre, le plus foncé", "#FF0A0C0F", GROUP_SURFACES),
            p("Brush.Layer1", "panneaux", "#FF11141A", GROUP_SURFACES),
            p("Brush.Layer2", "cartes, zones en creux", "#FF171B22", GROUP_SURFACES),
            p("Brush.Layer3", "boutons, champs de saisie", "#FF1E232B", GROUP_SURFACES),
            p("Brush.Layer4", "bouton survolé, infobulles", "#FF272D37", GROUP_SURFACES),
            p("Brush.Layer5", "bouton pressé", "#FF313845", GROUP_SURFACES),
            p("Brush.Hairline", "filets discrets", "#FF20252E", GROUP_SURFACES),
            p("Brush.Hairline.Strong", "bords, séparations nettes", "#FF2D3440", GROUP_SURFACES),
            f("Brush.Highlight", "reflet du haut d'une carte", "#0FFFFFFF", GROUP_SURFACES),
            f("Brush.Scrim", "voile sous un dialogue", "#B3050608", GROUP_SURFACES),
            p("Brush.Text.Primary", "texte courant, titres", "#FFEDF0F5", GROUP_TEXT),
            p("Brush.Text.Secondary", "texte secondaire", "#FFA7B0BE", GROUP_TEXT),
            p("Brush.Text.Muted", "légendes, libellés discrets", "#FF808A99", GROUP_TEXT),
            p("Brush.Text.Disabled", "texte désactivé", "#FF4E5664", GROUP_TEXT),
            same(
                "Brush.Text.Inverse",
                "texte sombre sur un aplat clair",
                "#FF0A0C0F",
                GROUP_TEXT,
                "Brush.Bg",
            ),
            f("Brush.OnAir", "ON AIR : trait et texte", "#FFFF4A4A", GROUP_AIR),
            f("Brush.OnAir.Fill", "ON AIR : aplat", "#FFD41F2B", GROUP_AIR),
            f("Brush.OnAir.OnFill", "ON AIR : texte sur l'aplat", "#FFFFFFFF", GROUP_AIR),
            f("Brush.OnAir.Soft", "ON AIR : fond teinté", "#29FF3E3E", GROUP_AIR),
            f("Brush.Ready", "PRÊT : trait et texte", "#FF34D27B", GROUP_AIR),
            f("Brush.Ready.Fill", "PRÊT : aplat", "#FF1FA65E", GROUP_AIR),
            f("Brush.Ready.OnFill", "PRÊT : texte sur l'aplat", "#FF03140A", GROUP_AIR),
            f("Brush.Ready.Soft", "PRÊT : fond teinté", "#2434D27B", GROUP_AIR),
            p(
                "Brush.Cue",
                "accent : traits et texte (aussi la pré-écoute)",
                "#FF4D9BFF",
                GROUP_ACCENT,
            ),
            p(
                "Brush.Cue.Fill",
                "accent : aplat des boutons principaux, texte blanc dessus",
                "#FF2468D1",
                GROUP_ACCENT,
            ),
            f("Brush.Cue.OnFill", "texte sur l'aplat de l'accent", "#FFFFFFFF", GROUP_ACCENT),
            alpha(
                "Brush.Cue.Soft",
                "accent : fond teinté",
                "#244D9BFF",
                GROUP_ACCENT,
                "Brush.Cue",
                0x24,
            ),
            alpha(
                "Brush.Cue.Line",
                "accent : bord d'un fond teinté",
                "#594D9BFF",
                GROUP_ACCENT,
                "Brush.Cue",
                0x59,
            ),
            mix(
                "Brush.Cue.Fill.Border",
                "bouton principal : bord",
                "#FF3A7BE0",
                GROUP_ACCENT,
                "Brush.Cue.Fill",
                "Brush.Cue",
                0.25,
            ),
            mix(
                "Brush.Cue.Fill.Hover",
                "bouton principal survolé",
                "#FF2E76E0",
                GROUP_ACCENT,
                "Brush.Cue.Fill",
                "Brush.Cue",
                0.12,
            ),
            same(
                "Brush.Cue.Fill.HoverBorder",
                "bouton principal survolé : bord",
                "#FF5A9BFF",
                GROUP_ACCENT,
                "Brush.Cue",
            ),
            mix(
                "Brush.Cue.Fill.Pressed",
                "bouton principal pressé",
                "#FF1F5CBA",
                GROUP_ACCENT,
                "Brush.Cue.Fill",
                "Brush.Bg",
                0.2,
            ),
            f("Brush.Warning", "AVERTISSEMENT : trait et texte", "#FFFFB224", GROUP_AIR),
            f("Brush.Warning.Fill", "AVERTISSEMENT : aplat", "#FFFFB224", GROUP_AIR),
            f("Brush.Warning.OnFill", "AVERTISSEMENT : texte sur l'aplat", "#FF1A1100", GROUP_AIR),
            f("Brush.Warning.Soft", "AVERTISSEMENT : fond teinté", "#24FFB224", GROUP_AIR),
            f("Brush.Error", "ERREUR : trait et texte", "#FFFF5C8A", GROUP_AIR),
            f("Brush.Error.Fill", "ERREUR : aplat", "#FFD6295E", GROUP_AIR),
            f("Brush.Error.OnFill", "ERREUR : texte sur l'aplat", "#FFFFFFFF", GROUP_AIR),
            f("Brush.Error.Soft", "ERREUR : fond teinté", "#26FF5C8A", GROUP_AIR),
            p("Brush.Info", "information : trait et texte", "#FF8FB8FF", GROUP_ACCENT),
            alpha(
                "Brush.Info.Soft",
                "information : fond teinté",
                "#1F8FB8FF",
                GROUP_ACCENT,
                "Brush.Info",
                0x1F,
            ),
            alpha(
                "Brush.Info.Line",
                "information : bord d'un fond teinté",
                "#3D8FB8FF",
                GROUP_ACCENT,
                "Brush.Info",
                0x3D,
            ),
            f("Brush.Mode.Auto", "mode AUTO : aplat", "#FF22C7E8", GROUP_MODES),
            f("Brush.Mode.Auto.OnFill", "mode AUTO : texte sur l'aplat", "#FF03161B", GROUP_MODES),
            f("Brush.Mode.Auto.Soft", "mode AUTO : fond teinté", "#2422C7E8", GROUP_MODES),
            f("Brush.Mode.Assist", "mode ASSIST : aplat", "#FFA98BFF", GROUP_MODES),
            f(
                "Brush.Mode.Assist.OnFill",
                "mode ASSIST : texte sur l'aplat",
                "#FF120A26",
                GROUP_MODES,
            ),
            f("Brush.Mode.Assist.Soft", "mode ASSIST : fond teinté", "#24A98BFF", GROUP_MODES),
            f("Brush.Mode.Live", "mode LIVE : aplat", "#FFFF8A3D", GROUP_MODES),
            f("Brush.Mode.Live.OnFill", "mode LIVE : texte sur l'aplat", "#FF1F0E02", GROUP_MODES),
            f("Brush.Mode.Live.Soft", "mode LIVE : fond teinté", "#24FF8A3D", GROUP_MODES),
            p("Brush.Focus", "anneau du focus clavier", "#FF9CC2FF", GROUP_ACCENT),
            p("Brush.Selection", "ligne sélectionnée", "#FF1C2838", GROUP_ACCENT),
            p("Brush.Selection.Border", "bord d'une ligne sélectionnée", "#FF3D5F8F", GROUP_ACCENT),
            p("Brush.Hover", "ligne survolée", "#FF1A1F27", GROUP_ACCENT),
            f("Brush.Type.Music", "nature : musique", "#FF6C9CFF", GROUP_TYPES),
            f("Brush.Type.Jingle", "nature : jingle", "#FFE8B54A", GROUP_TYPES),
            f("Brush.Type.Ad", "nature : publicité", "#FFF06A9B", GROUP_TYPES),
            f("Brush.Type.News", "nature : information", "#FF39B8B0", GROUP_TYPES),
            f("Brush.Type.Voicetrack", "nature : voice track", "#FFB48CFF", GROUP_TYPES),
            f("Brush.Type.Bed", "nature : tapis", "#FF8E9AAF", GROUP_TYPES),
            f("Brush.Type.Hook", "nature : extrait", "#FFD98E5A", GROUP_TYPES),
            f("Brush.Type.Stream", "nature : flux", "#FF7FA7C9", GROUP_TYPES),
            f("Brush.Type.Command", "nature : commande", "#FF9AA3B2", GROUP_TYPES),
            f("Brush.Meter.Low", "vumètre : niveau normal", "#FF2FC872", GROUP_METERS),
            f("Brush.Meter.Mid", "vumètre : niveau haut", "#FFFFB224", GROUP_METERS),
            f("Brush.Meter.High", "vumètre : saturation", "#FFFF4A4A", GROUP_METERS),
            mix(
                "Brush.Meter.Track",
                "vumètre : fond",
                "#FF161A21",
                GROUP_METERS,
                "Brush.Layer1",
                "Brush.Layer2",
                0.8,
            ),
            same(
                "Brush.Meter.Hold",
                "vumètre : crête tenue",
                "#FFEDF0F5",
                GROUP_METERS,
                "Brush.Text.Primary",
            ),
            mix(
                "Brush.Wave.Remaining",
                "forme d'onde : ce qui reste à jouer",
                "#FFD3DBE7",
                GROUP_METERS,
                "Brush.Text.Primary",
                "Brush.Bg",
                0.1,
            ),
            mix(
                "Brush.Wave.Played",
                "forme d'onde : ce qui est joué",
                "#FF3A4250",
                GROUP_METERS,
                "Brush.Layer5",
                "Brush.Text.Muted",
                0.1,
            ),
            f("Brush.Wave.Ready", "forme d'onde : prêt", "#FF7FDDA8", GROUP_METERS),
            mix(
                "Brush.Wave.Idle",
                "forme d'onde : au repos",
                "#FF5D6878",
                GROUP_METERS,
                "Brush.Text.Muted",
                "Brush.Bg",
                0.25,
            ),
            f("Brush.Marker.Intro", "repère : fin d'intro", "#FF34D27B", GROUP_METERS),
            f("Brush.Marker.Outro", "repère : outro", "#FFA98BFF", GROUP_METERS),
            f("Brush.Marker.Segue", "repère : enchaînement", "#FFFFB224", GROUP_METERS),
            f("Brush.Playhead", "tête de lecture", "#FFFFFFFF", GROUP_METERS),
        ]
    });
    &TOKENS
}

/// Les pinceaux de Design/FluentOverrides.axaml (controles standard), tous calcules ou fixes.
pub fn fluent_tokens() -> &'static [ThemeToken] {
    static TOKENS: LazyLock<Vec<ThemeToken>> = LazyLock::new(|| {
        vec![
            same(
                "TextControlSelectionHighlightColor",
                "texte sélectionné dans un champ",
                "#FF2468D1",
                GROUP_CONTROLS,
                "Brush.Cue.Fill",
            ),
            same(
                "SystemControlHighlightListLowBrush",
                "liste : survol",
                "#FF1A1F27",
                GROUP_CONTROLS,
                "Brush.Hover",
            ),
            mix(
                "SystemControlHighlightListMediumBrush",
                "liste : pressé",
                "#FF20262F",
                GROUP_CONTROLS,
                "Brush.Hover",
                "Brush.Text.Primary",
                0.04,
            ),
            same(
                "SystemControlHighlightListAccentLowBrush",
                "liste : sélection",
                "#FF1C2838",
                GROUP_CONTROLS,
                "Brush.Selection",
            ),
            mix(
                "SystemControlHighlightListAccentMediumBrush",
                "liste : sélection survolée",
                "#FF213044",
                GROUP_CONTROLS,
                "Brush.Selection",
                "Brush.Cue",
                0.06,
            ),
            mix(
                "SystemControlHighlightListAccentHighBrush",
                "liste : sélection pressée",
                "#FF26374E",
                GROUP_CONTROLS,
                "Brush.Selection",
                "Brush.Cue",
                0.12,
            ),
            mix(
                "ScrollBarThumbFill",
                "barre de défilement",
                "#FF3A424F",
                GROUP_CONTROLS,
                "Brush.Layer5",
                "Brush.Text.Muted",
                0.12,
            ),
            mix(
                "ScrollBarThumbFillPointerOver",
                "barre de défilement survolée",
                "#FF4A5363",
                GROUP_CONTROLS,
                "Brush.Layer5",
                "Brush.Text.Muted",
                0.3,
            ),
            mix(
                "ScrollBarThumbFillPressed",
                "barre de défilement pressée",
                "#FF5A6475",
                GROUP_CONTROLS,
                "Brush.Layer5",
                "Brush.Text.Muted",
                0.45,
            ),
            mix(
                "ScrollBarPanningThumbBackground",
                "barre de défilement au toucher",
                "#FF3A424F",
                GROUP_CONTROLS,
                "Brush.Layer5",
                "Brush.Text.Muted",
                0.12,
            ),
            f("ScrollBarTrackFill", "rail de défilement", "#00FFFFFF", GROUP_CONTROLS),
            f(
                "ScrollBarTrackFillPointerOver",
                "rail de défilement survolé",
                "#33000000",
                GROUP_CONTROLS,
            ),
            f(
                "ToggleSwitchKnobFillOn",
                "interrupteur : bouton allumé",
                "#FFFFFFFF",
                GROUP_CONTROLS,
            ),
            f(
                "ToggleSwitchKnobFillOnPointerOver",
                "interrupteur : bouton allumé survolé",
                "#FFFFFFFF",
                GROUP_CONTROLS,
            ),
        ]
    });
    &TOKENS
}

/// Couleurs (pas des pinceaux) de Design/FluentOverrides.axaml : l'accent des controles standard, lu par le theme Fluent. Elles se remplacent dans
/// les ressources de l'application, les autres jetons par la couleur de leur pinceau.
pub fn fluent_accents() -> &'static [ThemeToken] {
    static TOKENS: LazyLock<Vec<ThemeToken>> = LazyLock::new(|| {
        vec![
            same(
                "SystemAccentColor",
                "accent des contrôles standard",
                "#FF4D9BFF",
                GROUP_CONTROLS,
                "Brush.Cue",
            ),
            mix(
                "SystemAccentColorDark1",
                "accent assombri 1",
                "#FF3A86EC",
                GROUP_CONTROLS,
                "Brush.Cue",
                "Brush.Cue.Fill",
                0.33,
            ),
            mix(
                "SystemAccentColorDark2",
                "accent assombri 2",
                "#FF2C72D6",
                GROUP_CONTROLS,
                "Brush.Cue",
                "Brush.Cue.Fill",
                0.66,
            ),
            same(
                "SystemAccentColorDark3",
                "accent assombri 3",
                "#FF2468D1",
                GROUP_CONTROLS,
                "Brush.Cue.Fill",
            ),
            mix(
                "SystemAccentColorLight1",
                "accent éclairci 1",
                "#FF6CAEFF",
                GROUP_CONTROLS,
                "Brush.Cue",
                "#FFFFFF",
                0.2,
            ),
            mix(
                "SystemAccentColorLight2",
                "accent éclairci 2",
                "#FF8DC0FF",
                GROUP_CONTROLS,
                "Brush.Cue",
                "#FFFFFF",
                0.35,
            ),
            mix(
                "SystemAccentColorLight3",
                "accent éclairci 3",
                "#FFB0D3FF",
                GROUP_CONTROLS,
                "Brush.Cue",
                "#FFFFFF",
                0.5,
            ),
        ]
    });
    &TOKENS
}

/// Tous les pinceaux du poste.
pub fn brushes() -> &'static [ThemeToken] {
    &all()[..design_tokens().len() + fluent_tokens().len()]
}

/// Tous les elements : pinceaux et couleurs d'accent.
pub fn all() -> &'static [ThemeToken] {
    static TOKENS: LazyLock<Vec<ThemeToken>> = LazyLock::new(|| [design_tokens(), fluent_tokens(), fluent_accents()].concat());
    &TOKENS
}

/// Ce que choisit qui compose un theme : la seule partie d'une palette enregistree.
pub fn proposed() -> &'static [ThemeToken] {
    static TOKENS: LazyLock<Vec<ThemeToken>> =
        LazyLock::new(|| all().iter().filter(|t| t.kind == ThemeTokenKind::Proposed).cloned().collect());
    &TOKENS
}

/// Jeton d'une clé exacte.
pub fn find(key: &str) -> Option<&'static ThemeToken> {
    static BY_KEY: LazyLock<HashMap<&'static str, &'static ThemeToken>> =
        LazyLock::new(|| all().iter().map(|t| (t.key.as_str(), t)).collect());
    BY_KEY.get(key).copied()
}

/// Contrastes exiges, tous tenus par le theme d'origine (test) : WCAG AA (4,5:1) pour le texte sur ses fonds et pour les couleurs d'antenne,
/// 3:1 pour le focus et le survol d'un aplat, 2:1 pour le texte desactive (hors du champ d'AA, mais il doit rester distinct).
pub fn contrast_rules() -> &'static [ThemeContrastRule] {
    static RULES: LazyLock<Vec<ThemeContrastRule>> = LazyLock::new(build_rules);
    &RULES
}

fn build_rules() -> Vec<ThemeContrastRule> {
    const AIR_COLORS: [&str; 16] = [
        "Brush.OnAir",
        "Brush.Ready",
        "Brush.Warning",
        "Brush.Error",
        "Brush.Mode.Auto",
        "Brush.Mode.Assist",
        "Brush.Mode.Live",
        "Brush.Type.Music",
        "Brush.Type.Jingle",
        "Brush.Type.Ad",
        "Brush.Type.News",
        "Brush.Type.Voicetrack",
        "Brush.Type.Bed",
        "Brush.Type.Hook",
        "Brush.Type.Stream",
        "Brush.Type.Command",
    ];
    let mut rules = Vec::new();
    let mut on = |foreground: &str, minimum: f64, backgrounds: &[&str]| {
        rules.extend(backgrounds.iter().map(|b| ThemeContrastRule {
            foreground: foreground.to_owned(),
            background: (*b).to_owned(),
            minimum,
        }));
    };
    let s = TEXT_SURFACES;
    for color in AIR_COLORS {
        on(color, 4.5, s);
    }
    on("Brush.Text.Primary", 4.5, s);
    on(
        "Brush.Text.Primary",
        4.5,
        &["Brush.Layer4", "Brush.Layer5", "Brush.Hover", "Brush.Selection"],
    );
    on("Brush.Text.Secondary", 4.5, s);
    on("Brush.Text.Secondary", 4.5, &["Brush.Hover", "Brush.Selection"]);
    on("Brush.Text.Muted", 4.5, s);
    on("Brush.Text.Disabled", 2.0, s);
    on("Brush.Cue", 4.5, s);
    on("Brush.Info", 4.5, s);
    on("Brush.Focus", 3.0, s);
    on("Brush.Cue.OnFill", 4.5, &["Brush.Cue.Fill"]);
    on("Brush.Cue.OnFill", 3.0, &["Brush.Cue.Fill.Hover"]);
    rules
}

record! {
    /// Demande d'un theme sur mesure (contrat 1.18) : la description en quelques mots (300 caracteres au plus).
    pub struct ThemeProposalRequest {
        pub description: String,
    }
}

record! {
    /// Theme propose (contrat 1.18) : nom, remarque facultative, valeurs des jetons `ThemeTokenKind::Proposed` deja passees au garde-fou, et
    /// ce que le garde-fou a corrige, en francais. Le poste la repasse au garde-fou : la reponse du serveur reste une donnee.
    pub struct ThemeProposalDto {
        pub name: String,
        pub note: Option<String>,
        pub colors: IndexMap<String, String>,
        pub corrections: Vec<String>,
    }
}
