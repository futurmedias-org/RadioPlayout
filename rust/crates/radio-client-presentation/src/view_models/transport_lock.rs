//! Verrou de transport en AUTO, cote poste : l'automation tient l'antenne seule. PLAY NEXT, FADE, STOP, ON et les boutons de transport des decks sont
//! desactives ; leurs touches ecrivent [`hint`]. PFL, cartoucheur, modes et edition de playlist restent actifs. Le serveur applique la meme regle.

use crate::{shortcuts::shortcut_catalog::display, view_models::PlayoutMode};

/// Infobulle des boutons desactives, ligne d'aide sous les decks, refus des touches.
pub fn hint() -> String {
    format!(
        "Désactivé en AUTO (sécurité) : passez en ASSIST ({}) ou LIVE ({})",
        display("Ctrl+D2"),
        display("Ctrl+D3")
    )
}

pub fn applies(mode: PlayoutMode) -> bool {
    mode == PlayoutMode::Auto
}
