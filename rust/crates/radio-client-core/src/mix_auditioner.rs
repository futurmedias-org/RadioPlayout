//! Pré-écoute d'une transition. Porte de `MixAuditioner.cs`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::{AudioEngine, FadeCurve, MixBus, Player, PlayerItem, PlayerState, TimeSpan};

use crate::cue_auditioner::{millis, position_ms};
use crate::error::Result;
use crate::files::lock;
use crate::runtime;

/// Ce que l'éditeur de mix demande à entendre : la fin du précédent et le début du suivant, enchaînés comme à l'antenne.
#[derive(Debug, Clone, PartialEq)]
pub struct MixAuditionRequest {
    pub previous_path: String,
    pub previous_start_ms: i32,
    pub previous_cue_out_ms: i32,
    pub previous_segue_ms: i32,
    pub previous_fade_out_ms: i32,
    pub previous_gain_db: f32,
    pub next_path: String,
    pub next_cue_in_ms: i32,
    pub next_cue_out_ms: Option<i32>,
    pub next_fade_in_ms: i32,
    pub next_gain_db: f32,
    /// Arrêt automatique tant de ms après le départ du suivant (0 = jusqu'à la fin du suivant).
    pub stop_after_next_ms: i32,
}

impl Default for MixAuditionRequest {
    fn default() -> Self {
        MixAuditionRequest {
            previous_path: String::new(),
            previous_start_ms: 0,
            previous_cue_out_ms: 0,
            previous_segue_ms: 0,
            previous_fade_out_ms: 0,
            previous_gain_db: 0.0,
            next_path: String::new(),
            next_cue_in_ms: 0,
            next_cue_out_ms: None,
            next_fade_in_ms: 0,
            next_gain_db: 0.0,
            stop_after_next_ms: 15_000,
        }
    }
}

/// Pré-écoute d'une transition sur le bus PFL : deux players, le second armé sur le segue du premier (à l'échantillon près).
pub trait MixAudition: Send + Sync {
    fn is_available(&self) -> bool;
    /// Vrai de [`play_transition`](Self::play_transition) jusqu'à l'arrêt, la limite après le départ du suivant ou la fin du suivant, relève entre les deux players comprise.
    fn is_playing(&self) -> bool;
    /// Position dans le fichier précédent (ms), `None` quand il ne joue pas ou plus.
    fn previous_position_ms(&self) -> Option<i32>;
    /// Position dans le fichier suivant (ms), `None` tant qu'il n'est pas parti.
    fn next_position_ms(&self) -> Option<i32>;
    /// Crête linéaire (1 = 0 dBFS) de la transition entendue, par canal : les deux players additionnés ; (0, 0) quand rien ne joue.
    fn peak(&self) -> (f32, f32);
    fn play_transition(&self, request: &MixAuditionRequest) -> Result<()>;
    /// Arrête toujours les deux players, même si l'écoute semblait déjà finie ; idempotent.
    fn stop(&self);
}

/// Période de la surveillance interne : l'arrêt tombe au plus 40 ms après la limite.
pub(crate) const WATCH_PERIOD: Duration = Duration::from_millis(40);

/// Deux players sur le bus PFL : le précédent est chargé de son départ à son cue-out avec son segue et son fondu ; le suivant est chargé à son cue-in avec son fondu d'entrée et armé sur le
/// précédent : le thread audio le démarre à l'échantillon exact du segue, exactement comme l'automation. Aucun minuteur pour l'enchaînement, aucune dérive.
///
/// Une surveillance interne (tous les 40 ms, indépendante de l'interface) applique l'arrêt demandé après le départ du suivant et constate la fin de l'écoute : avant elle, la limite n'était
/// vérifiée que lorsque l'éditeur lisait la position du suivant, et l'éditeur cessait de la lire dès que la relève entre les deux players le faisait croire à l'arrêt ; le suivant jouait alors
/// jusqu'à sa fin, même fenêtre fermée. L'arrêt et la libération sont idempotents et sans danger depuis n'importe quel thread.
pub struct MixAuditioner(Arc<Inner>);

struct Inner {
    audio: Arc<AudioEngine>,
    pfl: Arc<MixBus>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    players: Option<(Arc<Player>, Arc<Player>)>,
    previous_start_ms: i32,
    next_start_ms: i32,
    stop_after_ms: i32,
    /// Transition demandée ; retombe à l'arrêt, sur la limite après le départ du suivant et à la fin naturelle de l'écoute.
    active: bool,
    /// Numéro de l'écoute : la surveillance d'une écoute remplacée s'arrête.
    run: u64,
    disposed: bool,
}

impl State {
    fn limit_reached(&self, next: &Player) -> bool {
        self.stop_after_ms > 0 && next.position() >= millis(self.stop_after_ms)
    }

    /// Il reste quelque chose à entendre : précédent en ouverture ou en lecture, suivant en lecture, ou suivant en attente de son départ alors que le segue du précédent est passé (la relève : le
    /// précédent vient de finir, le thread audio n'a pas encore rendu le premier bloc du suivant, ou le suivant finit de s'ouvrir). Un précédent fini avant son segue (fichier plus court que
    /// prévu) ou illisible ne fera jamais partir le suivant : l'écoute est finie, même si le suivant attend encore, prêt.
    fn sounding(&self) -> bool {
        use PlayerState::{Ended, Loading, Playing, Ready};
        let Some((previous, next)) = &self.players else { return false };
        let next = next.state();
        if next == Playing {
            return true;
        }
        match previous.state() {
            Loading | Ready | Playing => true,
            Ended => matches!(next, Loading | Ready) && segue_reached(previous),
            _ => false,
        }
    }

    /// Désarme puis arrête les deux players et la surveillance.
    fn halt(&mut self) {
        self.active = false;
        self.run += 1;
        if let Some((previous, next)) = &self.players {
            previous.arm_next(None);
            quiet(previous);
            quiet(next);
        }
    }
}

/// Le précédent a joué jusqu'à son segue : le thread audio a donc demandé le départ du suivant.
fn segue_reached(previous: &Player) -> bool {
    match (previous.segue_at(), previous.current_item()) {
        (Some(segue), Some(item)) => previous.position() + item.cue_in >= segue,
        _ => false,
    }
}

/// File de commandes saturée = thread audio arrêté : plus rien ne sonne, et une fermeture ne doit pas échouer pour autant.
fn quiet(player: &Player) {
    if let Err(e) = player.stop() {
        tracing::debug!("Écoute du mix : arrêt sans effet : {e}");
    }
}

impl MixAuditioner {
    pub fn new(audio: Arc<AudioEngine>, pfl_bus: Arc<MixBus>) -> Self {
        MixAuditioner(Arc::new(Inner {
            audio,
            pfl: pfl_bus,
            state: Mutex::default(),
        }))
    }

    /// Arrête et rend les players au moteur ; plus aucune écoute ensuite.
    pub fn dispose(&self) {
        let mut state = lock(&self.0.state);
        if state.disposed {
            return;
        }
        state.halt();
        state.disposed = true;
        if let Some((previous, next)) = state.players.take() {
            self.0.release(&previous);
            self.0.release(&next);
        }
    }
}

impl Drop for MixAuditioner {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl Inner {
    fn release(&self, player: &Arc<Player>) {
        if let Err(e) = self.audio.release_player(player, &self.pfl) {
            tracing::debug!("Écoute du mix : player non rendu : {e}");
        }
    }

    fn players(&self, state: &mut State) -> Result<(Arc<Player>, Arc<Player>)> {
        if let Some(players) = &state.players {
            return Ok(players.clone());
        }
        let previous = self.audio.create_player(&self.pfl)?;
        let next = self.audio.create_player(&self.pfl).inspect_err(|_| self.release(&previous))?;
        Ok(state.players.insert((previous, next)).clone())
    }

    /// Tic de la surveillance : limite après le départ du suivant, ou plus rien à entendre. Faux : cette écoute est finie.
    fn watch(&self, run: u64) -> bool {
        let mut state = lock(&self.state);
        if state.run != run || !state.active {
            return false;
        }
        let over = state
            .players
            .as_ref()
            .is_some_and(|(_, next)| next.state() == PlayerState::Playing && state.limit_reached(next));
        if over || !state.sounding() {
            state.halt();
        }
        state.active
    }
}

impl MixAudition for MixAuditioner {
    fn is_available(&self) -> bool {
        true
    }

    fn is_playing(&self) -> bool {
        let state = lock(&self.0.state);
        state.active && state.sounding()
    }

    fn previous_position_ms(&self) -> Option<i32> {
        let state = lock(&self.0.state);
        let (previous, _) = state.players.as_ref()?;
        (state.active && previous.state() == PlayerState::Playing).then(|| state.previous_start_ms.saturating_add(position_ms(previous)))
    }

    fn next_position_ms(&self) -> Option<i32> {
        let mut state = lock(&self.0.state);
        let next = Arc::clone(&state.players.as_ref()?.1);
        if !state.active || next.state() != PlayerState::Playing {
            return None;
        }
        let position = position_ms(&next);
        if state.limit_reached(&next) {
            state.halt();
            return None;
        }
        Some(state.next_start_ms.saturating_add(position))
    }

    /// Crête du bus PFL pendant l'écoute : la somme des deux players telle qu'on l'entend au casque (une saturation pendant le chevauchement se voit, là où la plus forte des deux crêtes la
    /// cacherait) ; (0, 0) hors écoute.
    fn peak(&self) -> (f32, f32) {
        if self.is_playing() {
            (self.0.pfl.peak_left(), self.0.pfl.peak_right())
        } else {
            (0.0, 0.0)
        }
    }

    fn play_transition(&self, r: &MixAuditionRequest) -> Result<()> {
        let mut state = lock(&self.0.state);
        if state.disposed {
            return Ok(()); // poste en cours de fermeture : plus de pré-écoute
        }
        let (previous, next) = self.0.players(&mut state)?;
        previous.arm_next(None);
        previous.stop()?;
        next.stop()?;
        let previous_start = r.previous_start_ms.max(0);
        let next_start = r.next_cue_in_ms.max(0);
        state.previous_start_ms = previous_start;
        state.next_start_ms = next_start;
        state.stop_after_ms = r.stop_after_next_ms;

        next.load(PlayerItem {
            gain_db: r.next_gain_db,
            ..PlayerItem::new(
                &r.next_path,
                millis(next_start),
                r.next_cue_out_ms.filter(|out| *out > next_start).map(millis),
                None,
                TimeSpan::ZERO,
            )
        })?;
        if r.next_fade_in_ms > 0 {
            next.set_start_fade_in(millis(r.next_fade_in_ms), FadeCurve::Logarithmic);
        }
        previous.load(PlayerItem {
            gain_db: r.previous_gain_db,
            ..PlayerItem::new(
                &r.previous_path,
                millis(previous_start),
                Some(r.previous_cue_out_ms).filter(|out| *out > previous_start).map(millis),
                Some(millis(previous_start.max(r.previous_segue_ms))),
                millis(r.previous_fade_out_ms.max(0)),
            )
        })?;
        previous.arm_next(Some(next));
        previous.play()?;
        state.active = true;
        state.run += 1;
        let (run, inner) = (state.run, Arc::downgrade(&self.0));
        drop(state);
        // La surveillance finit d'elle-même avec l'écoute, ou quand l'auditionneur disparaît.
        let _watch = runtime::spawn(async move {
            loop {
                tokio::time::sleep(WATCH_PERIOD).await;
                if !inner.upgrade().is_some_and(|inner| inner.watch(run)) {
                    return;
                }
            }
        });
        Ok(())
    }

    fn stop(&self) {
        let mut state = lock(&self.0.state);
        if !state.disposed {
            state.halt();
        }
    }
}
