//! Porte de `AutoTransportLock.cs`.
//!
//! Verrou de transport en AUTO (complement ADR-0008 du 2026-10, demande de l'exploitant) : en AUTO, l'automation tient l'antenne seule et aucun geste de
//! transport venu de l'exterieur ne peut l'interrompre par accident. Les commandes publiques listees ici sont refusees en AUTO, au serveur (API, `AirCommands`)
//! comme en studio local (`LocalAirController`) : un poste d'une ancienne version ou un appel direct a l'API est donc protege aussi. Pour agir, l'animateur passe
//! d'abord en ASSIST ou LIVE.
//!
//! L'automation interne n'est pas concernee : enchainement, heures fixes, bouche-trou, reprise de secours de la securite d'antenne, reprise du serveur apres
//! perte du client et listes d'actions programmees appellent [`AutomationEngine`](crate::AutomationEngine) directement (le moteur, lui, n'a pas de verrou).

use crate::playlist_model::PlayoutMode;

/// Refus ecrit au poste (cite tel quel dans la derniere information) et au journal d'audit.
pub const REFUSAL: &str = "Refusé en AUTO (sécurité) : passez en ASSIST ou LIVE";

/// Commandes publiques de transport : PLAY NEXT, FADE, STOP generaux, STOP / FADE d'un deck, PAUSE / REPRENDRE, reprise a l'heure courante (elle coupe le lecteur
/// en cours pour repartir ailleurs) et ON (jouer maintenant). Tout le reste (mode, edition de playlist, marqueurs, chargement d'heure) reste permis en AUTO.
pub const COMMANDS: &[&str] = &[
    "PlayNext",
    "Fade",
    "Stop",
    "StopEntry",
    "FadeEntry",
    "Pause",
    "Unpause",
    "Resume",
    "PlayNow",
];

/// La commande est un geste de transport (refusee en AUTO).
pub fn is_transport(kind: Option<&str>) -> bool {
    kind.is_some_and(|k| COMMANDS.contains(&k))
}

/// Vrai quand la commande doit etre refusee dans ce mode.
pub fn blocks(mode: PlayoutMode, kind: Option<&str>) -> bool {
    mode == PlayoutMode::Auto && is_transport(kind)
}
