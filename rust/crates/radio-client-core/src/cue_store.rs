//! Marqueurs d'un élément et pré-écoute de l'éditeur de cue. Porte de `ICueStore.cs`.

use async_trait::async_trait;
use radio_contracts::{ManualCuesDto, MediaCueDto};

use crate::error::Result;

/// Accès aux marqueurs d'un élément pour l'éditeur de cue. Implémenté par l'API ou en mémoire (tests, démo).
#[async_trait]
pub trait CueStore: Send + Sync {
    async fn get(&self, media_item_id: i64) -> Result<Option<MediaCueDto>>;
    async fn save(&self, media_item_id: i64, manual: &ManualCuesDto) -> Result<MediaCueDto>;

    /// Marqueur « aucun » (contrat 1.37) : `None` quand le magasin sait l'enregistrer ; sinon la phrase qui dit pourquoi « Supprimer » n'est pas offert (serveur trop ancien : il ignorerait
    /// le drapeau et remettrait l'automatique).
    fn none_unavailable_reason(&self) -> Option<&'static str> {
        None
    }
}

/// Pré-écoute (PFL) pour l'éditeur de cue : lecture d'un extrait sur le bus casque, jamais à l'antenne.
pub trait CueAudition: Send + Sync {
    /// Joue [`start_ms`, `end_ms`[ du fichier (`None` = jusqu'à la fin). Remplace la lecture en cours.
    fn play(&self, path: &str, start_ms: i32, end_ms: Option<i32>, gain_db: f32) -> Result<()>;
    fn stop(&self);
    fn is_playing(&self) -> bool;
    /// Position courante dans le fichier, en ms (`start_ms` + position lue).
    fn position_ms(&self) -> i32;
    fn is_available(&self) -> bool;
    /// Crête linéaire (1 = 0 dBFS) du dernier bloc joué par la pré-écoute, par canal ; (0, 0) quand rien ne joue. Lue par le vumètre de l'éditeur.
    fn peak(&self) -> (f32, f32);
}
