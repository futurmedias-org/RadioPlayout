//! Suivi d'une génération du log. Porte de `GenerationTracking.cs`.

use radio_contracts::GenerationJobDto;

/// Avancement d'une génération vu par le poste (contrat 1.27) : le dernier état relu au serveur, et `reconnecting` quand la dernière lecture a échoué (réseau, mandataire) et que le poste
/// réessaie : rien n'est arrêté sur le serveur.
#[derive(Debug, Clone, PartialEq)]
pub struct GenerationProgress {
    pub job: GenerationJobDto,
    pub reconnecting: bool,
}

/// Refus : une génération tourne déjà pour la station (409 generation_busy, ou ancien serveur). Rien n'a été lancé par ce poste.
#[derive(Debug, Clone, PartialEq)]
pub struct GenerationRunning {
    pub message: String,
    /// La génération suivie en cours (contrat 1.27), que le poste peut suivre ; `None` quand le verrou est tenu par la génération de la nuit, la ligne de commande ou un serveur plus ancien.
    pub running: Option<GenerationJobDto>,
}

/// Phrases du poste pour les générations courtes dont la réponse ne vient pas (« Régénérer l'heure », « Régénérer la suite »).
pub mod generation_outcome {
    pub const HOUR_UNKNOWN: &str =
        "Le serveur n'a pas répondu à temps : l'heure a peut-être été régénérée. Elle est relue ; vérifiez-la avant de recommencer.";
    pub const TAIL_UNKNOWN: &str = "Le serveur n'a pas répondu à temps : la suite de l'heure a peut-être été régénérée. L'heure est relue ; vérifiez-la avant de recommencer.";
    /// « Recharger l'heure » (contrat 1.35) sans réponse : la playlist d'antenne a peut-être été rechargée.
    pub const RELOAD_UNKNOWN: &str = "Le serveur n'a pas répondu à temps : l'heure a peut-être été rechargée dans la playlist d'antenne. Elle est relue ; vérifiez-la avant de recommencer.";

    /// Le serveur refuse la lecture de l'état pendant le suivi (code du téléphone redemandé, droit retiré) : la génération, elle, n'est pas refusée.
    pub fn follow_refused(why: &str) -> String {
        format!(
            "Le serveur ne laisse plus ce poste suivre la génération ({why}) : elle continue peut-être de son côté. Les heures sont relues ; vérifiez-les avant de relancer."
        )
    }
}
