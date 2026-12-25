//! Phrases du poste quand un geste sur un écran du LOG n'a pas de réponse ([`Error::LogEditOutcomeUnknown`](crate::Error::LogEditOutcomeUnknown)). Porte de `LogEditOutcome.cs`.

pub const SCREEN_REMOVAL: &str =
    "Le serveur n'a pas répondu : l'écran a peut-être été retiré de l'heure. L'heure est relue ; vérifiez-la avant de recommencer.";
pub const LINE_REMOVAL: &str =
    "Le serveur n'a pas répondu : la ligne a peut-être été retirée de l'écran. L'heure est relue ; vérifiez-la avant de recommencer.";
pub const SCREEN_MOVE: &str =
    "Le serveur n'a pas répondu : l'écran a peut-être été déplacé. L'heure est relue ; vérifiez-la avant de recommencer.";
