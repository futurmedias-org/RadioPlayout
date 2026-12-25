//! Pré-écoute de l'éditeur de cue. Porte de `CueAuditioner.cs`.

use std::sync::{Arc, Mutex};

use radio_audio::{AudioEngine, MixBus, Player, PlayerItem, PlayerState, TimeSpan};

use crate::cue_store::CueAudition;
use crate::error::Result;
use crate::files::lock;

/// Un player dédié sur un bus PFL, un extrait à la fois. Le bus PFL est une sortie distincte (casque) : rien de ce qui est joué ici ne part à l'antenne. L'arrêt et la libération sont
/// idempotents et peuvent être appelés de n'importe quel thread (fermeture de fenêtre, sortie du poste).
pub struct CueAuditioner {
    audio: Arc<AudioEngine>,
    pfl: Arc<MixBus>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    player: Option<Arc<Player>>,
    start_ms: i32,
    /// Lecture demandée et pas d'arrêt depuis (le thread audio peut ne pas avoir encore confirmé le départ : chargement, prêt).
    armed: bool,
    disposed: bool,
}

impl State {
    fn stop(&mut self) {
        self.armed = false;
        if let Some(player) = &self.player
            && let Err(e) = player.stop()
        {
            // File de commandes saturée = thread audio arrêté : plus rien ne sonne, la fermeture ne doit pas échouer pour autant.
            tracing::debug!("Pré-écoute : arrêt sans effet : {e}");
        }
    }
}

impl CueAuditioner {
    pub fn new(audio: Arc<AudioEngine>, pfl_bus: Arc<MixBus>) -> Self {
        CueAuditioner {
            audio,
            pfl: pfl_bus,
            state: Mutex::default(),
        }
    }

    /// Arrête et rend le player au moteur ; plus aucune pré-écoute ensuite.
    pub fn dispose(&self) {
        let mut state = lock(&self.state);
        state.disposed = true;
        state.stop();
        if let Some(player) = state.player.take()
            && let Err(e) = self.audio.release_player(&player, &self.pfl)
        {
            tracing::debug!("Pré-écoute : player non rendu : {e}");
        }
    }
}

impl Drop for CueAuditioner {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl CueAudition for CueAuditioner {
    fn play(&self, path: &str, start_ms: i32, end_ms: Option<i32>, gain_db: f32) -> Result<()> {
        let mut state = lock(&self.state);
        if state.disposed {
            return Ok(()); // poste en cours de fermeture : plus de pré-écoute
        }
        let player = match &state.player {
            Some(player) => Arc::clone(player),
            None => Arc::clone(state.player.insert(self.audio.create_player(&self.pfl)?)),
        };
        let start = start_ms.max(0);
        state.start_ms = start;
        state.armed = true;
        player.load(PlayerItem {
            gain_db,
            ..PlayerItem::new(
                path,
                millis(start),
                end_ms.filter(|end| *end > start).map(millis),
                None,
                TimeSpan::ZERO,
            )
        })?;
        player.play()?;
        Ok(())
    }

    /// Arrête toujours, que la lecture ait été vue ou non (fermeture de l'éditeur, Échap) : sans effet si rien ne joue.
    fn stop(&self) {
        lock(&self.state).stop();
    }

    /// Vrai dès la demande de lecture et tant qu'elle n'est pas finie : pendant l'ouverture du fichier le player est encore en chargement ; sans cela l'éditeur de cue croyait la lecture
    /// arrêtée au premier tic (tête de lecture figée, Espace relançait au lieu de mettre en pause).
    fn is_playing(&self) -> bool {
        let state = lock(&self.state);
        state.player.as_ref().is_some_and(|p| match p.state() {
            PlayerState::Playing => true,
            PlayerState::Loading | PlayerState::Ready => state.armed,
            _ => false,
        })
    }

    fn position_ms(&self) -> i32 {
        let state = lock(&self.state);
        state.player.as_ref().map_or(0, |p| state.start_ms.saturating_add(position_ms(p)))
    }

    fn is_available(&self) -> bool {
        true
    }

    /// Crête du player de pré-écoute (avant le bus : ce que joue l'éditeur, pas les autres sources du casque) ; (0, 0) hors lecture, en pause et dès l'arrêt (sans attendre que le thread audio
    /// l'ait traité).
    fn peak(&self) -> (f32, f32) {
        let state = lock(&self.state);
        match &state.player {
            Some(p) if state.armed && p.state() == PlayerState::Playing && !p.is_paused() => (p.peak_left(), p.peak_right()),
            _ => (0.0, 0.0),
        }
    }
}

pub(crate) fn millis(ms: i32) -> TimeSpan {
    TimeSpan::from_millis(i64::from(ms))
}

/// Position lue depuis le cue-in, en ms entières.
pub(crate) fn position_ms(player: &Player) -> i32 {
    player.position().total_milliseconds() as i32
}
