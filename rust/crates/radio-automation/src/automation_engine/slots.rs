//! Players du moteur : un slot par player d'antenne, une reserve de players pour les voix posees.

use std::sync::{Arc, Mutex};

use radio_audio::{AudioError, FadeCurve, MixBus, OverlayCue, Player, PlayerState, TimeSpan};
use radio_contracts::{DateTime, VoiceDuckDto, VoiceOverlayDto};

use crate::playlist_model::EntryRef;
use crate::sync::lock;

/// Coupure d'une voix posee quand son hote part avant l'heure (stop, saut, fondu, PLAY NEXT, heure fixe).
pub(super) const OVERLAY_CUT_FADE: TimeSpan = TimeSpan::from_millis(300);

/// Un player d'antenne et la ligne qu'il tient. La boucle est seule a ecrire (sauf [`update_cues`](super::AutomationEngine::update_cues), comme en C#) ; les autres threads lisent.
///
/// Le verrou est une feuille : une fermeture de [`read`](Self::read) ou de [`write`](Self::write) ne touche ni a la playlist ni a un autre slot.
pub(super) struct Slot {
    pub player: Arc<Player>,
    pub bus: Arc<MixBus>,
    state: Mutex<SlotState>,
}

#[derive(Default)]
pub(super) struct SlotState {
    pub entry: Option<EntryRef>,
    pub started: bool,
    pub cut_requested: bool,
    /// Segue atteint en AUTO sans suivant arme (pas pret, heure souple a venir) : le suivant part des qu'il peut.
    pub segue_missed: bool,
    /// Decalage applique au cue-in (reprise en cours d'element) : position reelle = position du player + `start_offset`.
    pub start_offset: TimeSpan,
    /// Reprise apres redemarrage pas encore confirmee par le thread audio : le depart d'origine est garde.
    pub restart_start: bool,
    /// Audio perdu pendant l'arret (reprise apres redemarrage) : retire de la duree jouee de l'as-run.
    pub resume_gap: TimeSpan,
    /// Note d'as-run de la ligne reprise apres redemarrage.
    pub resume_note: Option<String>,
    /// Voix posee pendant l'element du slot, prechargee avec lui.
    pub overlay: Option<Arc<OverlayVoice>>,
    /// Baisse sous un voice track voisin (precedent arme sur le VT, ou suivant arme par lui).
    pub duck: Option<(Arc<OverlayCue>, DuckKey)>,
}

/// Ce qui a servi a construire une baisse : elle n'est reconstruite que si cela change, aucune allocation par tour.
#[derive(Clone, PartialEq)]
pub(super) struct DuckKey {
    pub voice_track_id: i64,
    pub host_next_start_ms: i32,
    pub start_offset: TimeSpan,
    pub vt_cue_in_ms: i32,
    pub vt_next_start_ms: i32,
    pub vt_cue_out_ms: i32,
    pub duck: VoiceDuckDto,
}

impl Slot {
    pub fn new(player: Arc<Player>, bus: Arc<MixBus>) -> Self {
        Slot {
            player,
            bus,
            state: Mutex::default(),
        }
    }

    pub fn read<R>(&self, f: impl FnOnce(&SlotState) -> R) -> R {
        f(&lock(&self.state))
    }

    pub fn write<R>(&self, f: impl FnOnce(&mut SlotState) -> R) -> R {
        f(&mut lock(&self.state))
    }

    pub fn entry(&self) -> Option<EntryRef> {
        self.read(|s| s.entry.clone())
    }

    pub fn started(&self) -> bool {
        self.read(|s| s.started)
    }

    pub fn cut_requested(&self) -> bool {
        self.read(|s| s.cut_requested)
    }

    pub fn entry_id(&self) -> Option<i64> {
        self.read(|s| s.entry.as_ref().map(EntryRef::id))
    }

    pub fn holds(&self, entry_id: i64) -> bool {
        self.entry_id() == Some(entry_id)
    }

    /// La ligne du slot, s'il est demarre.
    pub fn on_air(&self) -> Option<EntryRef> {
        self.read(|s| s.entry.clone().filter(|_| s.started))
    }

    pub fn is_free(&self) -> bool {
        self.read(|s| s.entry.is_none()) && !self.is_playing()
    }

    pub fn is_playing(&self) -> bool {
        self.player.state() == PlayerState::Playing
    }

    /// Position dans la ligne, reprise en cours d'element comprise.
    pub fn position(&self) -> TimeSpan {
        self.player.position() + self.read(|s| s.start_offset)
    }

    /// Temps restant avant le segue (depart du suivant) de l'element d'un slot demarre ; negatif une fois le segue passe.
    pub fn remaining_to_segue(&self, entry: &EntryRef) -> TimeSpan {
        air_before_segue(entry) - self.position()
    }

    pub fn plays_next(&self, next: &Slot) -> bool {
        self.player.armed_next().is_some_and(|p| Arc::ptr_eq(&p, &next.player))
    }

    /// Retire la baisse sous un VT voisin (le fondu de segue de la ligne revient de lui-meme). `restore` : la ligne joue et la descente avait commence (VT retire au dernier
    /// moment) : elle remonte, sauf si sa propre voix posee la tient baissee.
    pub fn clear_duck(&self, restore: bool) -> Result<(), AudioError> {
        let Some((cue, _)) = self.write(|s| s.duck.take()) else {
            return Ok(());
        };
        self.player.arm_duck(None);
        if restore && self.read(|s| s.started && s.overlay.is_none()) && self.player.position_frames() >= cue.duck_start_frame() {
            self.player.ramp_gain(1.0, OVERLAY_CUT_FADE)?;
        }
        Ok(())
    }

    /// L'hote ne joue plus sa voix (coupe avant l'heure, saute, libere, recharge) : la cue est desarmee (la voix ne partira plus, meme pendant le fondu de l'hote) ; une voix qui
    /// parle est coupee en [`OVERLAY_CUT_FADE`], une voix pas encore partie est liberee sans trace.
    pub fn drop_overlay(&self) -> Result<(), AudioError> {
        self.player.arm_overlay(None);
        let Some(voice) = self.write(|s| s.overlay.take()) else {
            return Ok(());
        };
        if voice.player.state() == PlayerState::Playing {
            voice.write(|v| {
                v.host = None;
                v.cut_requested = true;
            });
            voice.player.fade_out(OVERLAY_CUT_FADE, FadeCurve::Logarithmic)?;
            if let Some(line) = voice.read(|v| v.line.clone()) {
                tracing::info!("Voix pendant {} coupee avec son element", line.entry);
            }
            return Ok(());
        }
        voice.player.stop()?;
        voice.free();
        Ok(())
    }
}

/// Temps d'antenne d'une ligne, du cue-in au depart du suivant.
pub(super) fn air_before_segue(entry: &EntryRef) -> TimeSpan {
    entry.with(|e| TimeSpan::from_millis((e.next_start_ms() - e.cue_in_ms()).into()))
}

/// Entre deux slots demarres : celui qui joue vraiment, puis celui qui n'est pas en fondu, puis celui qui a le plus de temps devant lui.
pub(super) fn is_more_on_air((a, a_entry): (&Slot, &EntryRef), (b, b_entry): (&Slot, &EntryRef)) -> bool {
    let playing = (a.is_playing(), b.is_playing());
    if playing.0 != playing.1 {
        return playing.0;
    }
    let cut = (a.cut_requested(), b.cut_requested());
    if cut.0 != cut.1 {
        return !cut.0;
    }
    a.remaining_to_segue(a_entry) > b.remaining_to_segue(b_entry)
}

/// Player de voix posee (complement ADR-0014 du 2026-10-01), pris dans une reserve par bus, lie a la ligne hote tant qu'il sert.
pub(super) struct OverlayVoice {
    pub player: Arc<Player>,
    pub bus: Arc<MixBus>,
    state: Mutex<VoiceState>,
}

#[derive(Default)]
pub(super) struct VoiceState {
    /// Slot hote tant qu'il tient la ligne ; `None` quand la voix finit seule apres lui.
    pub host: Option<Arc<Slot>>,
    /// Ligne hote (as-run) ; `None` = player libre.
    pub line: Option<VoiceLine>,
    pub cut_requested: bool,
    pub started_at_utc: Option<DateTime>,
}

#[derive(Clone)]
pub(super) struct VoiceLine {
    pub entry: EntryRef,
    pub overlay: Arc<VoiceOverlayDto>,
    pub cue: Arc<OverlayCue>,
    /// Numero de ce chargement, repris par les evenements du player.
    pub tag: i64,
}

impl OverlayVoice {
    pub fn new(player: Arc<Player>, bus: Arc<MixBus>) -> Self {
        OverlayVoice {
            player,
            bus,
            state: Mutex::default(),
        }
    }

    pub fn read<R>(&self, f: impl FnOnce(&VoiceState) -> R) -> R {
        f(&lock(&self.state))
    }

    pub fn write<R>(&self, f: impl FnOnce(&mut VoiceState) -> R) -> R {
        f(&mut lock(&self.state))
    }

    pub fn in_use(&self) -> bool {
        self.read(|v| v.line.is_some())
    }

    pub fn started_at_utc(&self) -> Option<DateTime> {
        self.read(|v| v.started_at_utc)
    }

    pub fn free(&self) {
        let old = self.write(std::mem::take);
        drop(old); // hors verrou : il peut tenir la derniere reference d'un slot
    }
}
