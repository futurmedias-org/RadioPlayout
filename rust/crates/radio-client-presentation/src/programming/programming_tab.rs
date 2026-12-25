use std::rc::Weak;

use radio_contracts::perm;
use radio_ui::{bindable, bindable_enum};

use super::ProgrammingScreenViewModel;
use crate::shortcuts::{ShortcutScope, shortcut_catalog as catalog};

bindable_enum! {
    /// Onglets, dans l'ordre du metier : on lit le LOG, on affecte la GRILLE, on construit les HORLOGES qu'elle affecte, puis le reste.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
    pub enum ProgrammingTab {
        #[default]
        Log,
        Grid,
        Clocks,
        Sequences,
        Rules,
        Campaigns,
        VoiceTracks,
    }
}

impl ProgrammingTab {
    /// Nom ecrit dans la barre d'onglets.
    pub fn label(self) -> &'static str {
        match self {
            Self::Log => "LOG",
            Self::Grid => "GRILLE",
            Self::Clocks => "HORLOGES",
            Self::Sequences => "SÉQUENCES",
            Self::Rules => "RÈGLES",
            Self::Campaigns => "CAMPAGNES",
            Self::VoiceTracks => "VOICE TRACK",
        }
    }

    fn icon_key(self) -> &'static str {
        match self {
            Self::Log => "Icon.list",
            Self::Grid => "Icon.layout-grid",
            Self::Clocks => "Icon.clock",
            Self::Sequences => "Icon.list-music",
            Self::Rules => "Icon.sliders-horizontal",
            Self::Campaigns => "Icon.megaphone",
            Self::VoiceTracks => "Icon.mic",
        }
    }

    /// Ce que l'onglet fait.
    fn summary(self) -> &'static str {
        match self {
            Self::Log => "la journée heure par heure, conflits, retouches",
            Self::Grid => "horloge et séquence de chaque heure de la semaine",
            Self::Clocks => "le déroulé d'une heure, créneau par créneau",
            Self::Sequences => "l'ordre des catégories musicales de chaque bloc",
            Self::Rules => "séparations et assouplissement du tirage",
            Self::Campaigns => "spots, période et passages réservés par écran",
            Self::VoiceTracks => "les voix à préparer à l'avance, heure par heure",
        }
    }

    /// Droit qu'il faut pour y modifier quelque chose.
    pub fn edit_permission(self) -> &'static str {
        match self {
            Self::Log => perm::PROGRAMMATION_LOG,
            Self::Grid => perm::PROGRAMMATION_GRILLE,
            Self::Clocks | Self::Sequences => perm::PROGRAMMATION_HORLOGES,
            Self::Rules => perm::PROGRAMMATION_REGLES,
            Self::Campaigns => perm::PROGRAMMATION_CAMPAGNES,
            Self::VoiceTracks => perm::VOIX_ENREGISTRER,
        }
    }

    /// Ses touches dans le catalogue.
    pub fn shortcut_scope(self) -> ShortcutScope {
        match self {
            Self::Log => ShortcutScope::Log,
            Self::Grid => ShortcutScope::Grid,
            Self::Clocks => ShortcutScope::Clocks,
            Self::Sequences => ShortcutScope::Sequences,
            Self::Rules => ShortcutScope::Rules,
            Self::Campaigns => ShortcutScope::Campaigns,
            Self::VoiceTracks => ShortcutScope::VoiceTracks,
        }
    }

    /// Argument de lancement qui ouvre un onglet ; le dernier l'emporte.
    pub fn from_arguments<S: AsRef<str>>(arguments: impl IntoIterator<Item = S>) -> Option<Self> {
        let of = |argument: S| {
            Some(match argument.as_ref().to_lowercase().as_str() {
                "--log-editor" => Self::Log,
                "--grid" => Self::Grid,
                "--clocks" => Self::Clocks,
                "--sequences" => Self::Sequences,
                "--rules" => Self::Rules,
                "--campaigns" => Self::Campaigns,
                _ => return None,
            })
        };
        arguments.into_iter().filter_map(of).last()
    }
}

/// Un onglet dans la barre : nom, icone, geste, « ● » quand il garde des modifications, et le nombre de voix a enregistrer apres VOICE TRACK.
#[derive(Debug)]
pub struct ProgrammingTabItem {
    screen: Weak<ProgrammingScreenViewModel>,
    pub tab: ProgrammingTab,
    pub label: &'static str,
    pub icon_key: &'static str,
    pub summary: &'static str,
    pub gesture: String,
}

bindable!(ProgrammingTabItem { tab, label, icon_key, summary, gesture, fn tool_tip, fn is_selected, fn has_unsaved, fn count_text, fn has_count });

impl ProgrammingTabItem {
    pub(super) fn new(screen: Weak<ProgrammingScreenViewModel>, tab: ProgrammingTab) -> Self {
        Self {
            screen,
            tab,
            label: tab.label(),
            icon_key: tab.icon_key(),
            summary: tab.summary(),
            gesture: catalog::display(&format!("Alt+D{}", tab as usize + 1)),
        }
    }

    pub fn is_selected(&self) -> bool {
        self.screen.upgrade().is_some_and(|screen| screen.selected_tab.get() == self.tab)
    }

    pub fn has_unsaved(&self) -> bool {
        self.screen.upgrade().is_some_and(|screen| screen.is_dirty(self.tab))
    }

    /// Voix a enregistrer de la periode affichee ; vide : rien.
    pub fn count_text(&self) -> String {
        let count = match self.tab {
            ProgrammingTab::VoiceTracks => self.screen.upgrade().map_or(0, |screen| screen.voice_page.to_record()),
            _ => 0,
        };
        if count > 0 { count.to_string() } else { String::new() }
    }

    pub fn has_count(&self) -> bool {
        !self.count_text().is_empty()
    }

    pub fn tool_tip(&self) -> String {
        let mut text = format!("{} · {} ({})", self.label, self.summary, self.gesture);
        if self.has_unsaved() {
            text.push_str("\nModifications non enregistrées");
        }
        let count = self.count_text();
        if !count.is_empty() {
            text.push_str(&format!("\n{count} voix à enregistrer"));
        }
        text
    }
}
