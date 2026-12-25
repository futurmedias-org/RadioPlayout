use std::rc::Rc;

use radio_ui::bindable;

/// Une bibliotheque ou une ressource tierce embarquee par le poste, et sa licence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThirdPartyLicense {
    pub name: &'static str,
    pub version: &'static str,
    pub license: &'static str,
    /// A quoi elle sert (« Use » pour les vues).
    pub use_: &'static str,
}

bindable!(record ThirdPartyLicense { name, version, license, use_ });

const LICENSES: [ThirdPartyLicense; 12] = [
    ThirdPartyLicense::new("Avalonia", "11.3.22", "MIT", "interface du poste"),
    ThirdPartyLicense::new("Avalonia.Controls.DataGrid", "11.3.13", "MIT", "grille de la médiathèque"),
    ThirdPartyLicense::new("SkiaSharp, HarfBuzzSharp", "avec Avalonia", "MIT", "dessin et texte"),
    ThirdPartyLicense::new("CommunityToolkit.Mvvm", "8.3.2", "MIT", "ViewModels"),
    ThirdPartyLicense::new("Microsoft.Extensions.DependencyInjection", "8.0.1", "MIT", "composition du poste"),
    ThirdPartyLicense::new(".NET", "8", "MIT", "environnement d'exécution"),
    ThirdPartyLicense::new(
        "miniaudio",
        "0.11.26",
        "domaine public ou MIT-0",
        "sorties et micro (WASAPI, Core Audio) par la bibliothèque radioaudio (LICENSE-miniaudio.txt)",
    ),
    ThirdPartyLicense::new("NAudio", "2.2.1", "MIT", "ASIO et décodeur de secours sous Windows"),
    ThirdPartyLicense::new("Inter", "4.1", "SIL OFL 1.1", "police de l'interface (OFL-Inter.txt)"),
    ThirdPartyLicense::new(
        "JetBrains Mono",
        "2.304",
        "SIL OFL 1.1",
        "chiffres à chasse fixe (OFL-JetBrainsMono.txt)",
    ),
    ThirdPartyLicense::new("Lucide", "icônes", "ISC", "icônes (LICENSE-Lucide.txt)"),
    ThirdPartyLicense::new(
        "FFmpeg",
        "outil séparé",
        "LGPL 2.1 ou ultérieure (GPL selon la construction)",
        "décodage, lancé à part, jamais lié au poste",
    ),
];

impl ThirdPartyLicense {
    const fn new(name: &'static str, version: &'static str, license: &'static str, use_: &'static str) -> Self {
        Self {
            name,
            version,
            license,
            use_,
        }
    }
}

pub fn licenses() -> Vec<Rc<ThirdPartyLicense>> {
    LICENSES.map(Rc::new).into()
}
