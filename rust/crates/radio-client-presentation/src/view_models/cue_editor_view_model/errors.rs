//! Messages de `cue_rules` (contrat partage, sans accents, « cue-in / segue / hook ») dans le vocabulaire du poste.

use radio_ui::instruments::CueMarker;

/// Un message inconnu est rendu tel quel.
pub fn say(error: &str) -> &str {
    match error {
        "Le cue-in ne peut pas etre negatif." => "Le début ne peut pas être négatif.",
        "Le cue-out depasse la fin du fichier." => "La fin dépasse la fin du fichier.",
        "Le cue-out doit etre apres le cue-in." => "La fin doit être après le début.",
        "La fin d'intro doit etre entre le cue-in et le cue-out." => "La fin d'intro doit être entre le début et la fin.",
        "Le point de segue doit etre entre le cue-in et le cue-out." => "L'enchaînement doit être entre le début et la fin.",
        "Le debut d'outro doit etre entre le cue-in et le cue-out." => "L'outro doit commencer entre le début et la fin.",
        "La fin d'intro doit preceder le segue." => "La fin d'intro doit précéder l'enchaînement.",
        "Le fondu d'entree doit etre entre 0 et 30 s." => "Le fondu d'entrée doit durer de 0 à 30 s.",
        "Le fondu de sortie doit etre entre 0 et 30 s." => "Le fondu de sortie doit durer de 0 à 30 s.",
        "Le gain doit etre entre -30 et +20 dB." => "Le gain doit être entre −30 et +20 dB.",
        "Intro 2 doit suivre la fin d'intro et preceder le cue-out." => "Intro 2 doit suivre la fin d'intro et précéder la fin.",
        "Intro 3 doit suivre Intro 2 et preceder le cue-out." => "Intro 3 doit suivre Intro 2 et précéder la fin.",
        "Le debut du hook doit etre entre le cue-in et le cue-out." => "Le début d'extrait doit être entre le début et la fin.",
        "La fin du hook doit suivre son debut et preceder le cue-out." => "La fin d'extrait doit suivre son début et précéder la fin.",
        "Le fondu du hook doit etre entre 0 et 30 s." => "Le fondu de l'extrait doit durer de 0 à 30 s.",
        "Le hook demande un debut et une fin." => "L'extrait demande un début et une fin.",
        "Le debut de boucle doit etre entre le cue-in et le cue-out." => "Le début de boucle doit être entre le début et la fin.",
        "La fin de boucle doit suivre son debut d'au moins 100 ms et preceder le cue-out." => {
            "La fin de boucle doit suivre son début d'au moins 100 ms et précéder la fin."
        }
        "La boucle demande un debut et une fin." => "La boucle demande un début et une fin.",
        "L'ancre doit etre entre le cue-in et le cue-out." => "L'ancre doit être entre le début et la fin.",
        _ => error,
    }
}

/// Marqueurs concernes par un message, pour l'ecrire sur la bonne ligne. Vide : erreur globale (fondu, gain).
pub fn markers_of(error: &str) -> &'static [CueMarker] {
    let e = error.to_lowercase();
    if e.starts_with("le cue-in") {
        &[CueMarker::CueIn]
    } else if e.starts_with("le cue-out") {
        &[CueMarker::CueOut]
    } else if e.starts_with("la fin d'intro") {
        if e.contains("segue") {
            &[CueMarker::IntroEnd, CueMarker::Segue]
        } else {
            &[CueMarker::IntroEnd]
        }
    } else if e.starts_with("intro 2") {
        &[CueMarker::Intro2]
    } else if e.starts_with("intro 3") {
        &[CueMarker::Intro3]
    } else if e.starts_with("le point de segue") {
        &[CueMarker::Segue]
    } else if e.starts_with("le debut d'outro") {
        &[CueMarker::OutroStart]
    } else if e.contains("hook") {
        &[CueMarker::HookIn, CueMarker::HookOut]
    } else if e.contains("boucle") {
        &[CueMarker::LoopIn, CueMarker::LoopOut]
    } else if e.contains("ancre") {
        &[CueMarker::Anchor]
    } else {
        &[]
    }
}
