//! Ce que la fenêtre de voice tracking demande à l'audio du studio. Porte de `VoiceTrackStudio.cs`.

use radio_automation::PlaylistEntry;
use radio_contracts::{CuePointsDto, VoiceOverlayDto};

use crate::error::Result;

/// Crête réelle du signal traité depuis le dernier appel (0..1 linéaire), remise à zéro à chaque lecture : la piste VOIX de la fenêtre de voice tracking se dessine à chaque tic d'interface sans
/// rater une crête entre deux tics. Implémentée par [`StudioVoiceTrackAudio`](crate::StudioVoiceTrackAudio) (micro réel) et par la session de démonstration.
pub trait VoiceTrackLiveWave: Send + Sync {
    fn take_peak(&self) -> f32;
}

/// Ce que la fenêtre demande à entendre après la prise : le résultat comme il passera à l'antenne, depuis `lead_in_ms` avant le début de la voix (fin de A avec son enchaînement révisé et son
/// fondu, puis la voix, puis B lancé au segue du VT). `previous` et `next` suivent le plan (`None` quand la voix se pose sur un seul élément).
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceTrackReplayRequest {
    pub previous: Option<PlaylistEntry>,
    pub previous_cues: Option<CuePointsDto>,
    pub voice_track: PlaylistEntry,
    pub next: Option<PlaylistEntry>,
    pub lead_in_ms: i32,
    /// Arrêt automatique tant de ms après le départ de B (0 = jusqu'à la fin de B).
    pub stop_after_next_ms: i32,
}

impl VoiceTrackReplayRequest {
    /// 3 s avant la voix, 15 s après le départ de B.
    pub fn new(
        previous: Option<PlaylistEntry>,
        previous_cues: Option<CuePointsDto>,
        voice_track: PlaylistEntry,
        next: Option<PlaylistEntry>,
    ) -> Self {
        VoiceTrackReplayRequest {
            previous,
            previous_cues,
            voice_track,
            next,
            lead_in_ms: 3000,
            stop_after_next_ms: 15_000,
        }
    }
}

/// Réécoute du résultat d'une prise sur le bus d'écoute : trois players chaînés par le segue (A arme la voix, la voix arme B), à l'échantillon près, comme l'automation. Positions en ms dans
/// chaque fichier, `None` quand le fichier ne joue pas (encore ou plus).
pub trait VoiceTrackReplay: Send + Sync {
    fn is_replaying(&self) -> bool;
    fn previous_position_ms(&self) -> Option<i32>;
    fn voice_position_ms(&self) -> Option<i32>;
    fn next_position_ms(&self) -> Option<i32>;
    fn play_result(&self, request: &VoiceTrackReplayRequest) -> Result<()>;
    fn stop_replay(&self);
}

/// Réécoute d'une voix posée pendant un élément (complément ADR-0014 du 2026-10-01) : l'hôte depuis `lead_in_ms` avant la voix, la voix armée sur lui à l'échantillon près et l'hôte baissé
/// dessous, par le mécanisme de l'antenne (`OverlayCue`) sur le bus d'écoute. Positions en ms dans chaque fichier, `None` quand il ne joue pas.
pub trait VoiceOverReplay: Send + Sync {
    fn is_replaying(&self) -> bool;
    fn host_replay_position_ms(&self) -> Option<i32>;
    fn voice_replay_position_ms(&self) -> Option<i32>;
    fn play_overlay(&self, host: &PlaylistEntry, overlay: &VoiceOverlayDto, lead_in_ms: i32) -> Result<()>;
    fn stop_replay(&self);
}
