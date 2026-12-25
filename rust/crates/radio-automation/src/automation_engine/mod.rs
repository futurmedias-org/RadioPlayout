//! Porte de `AutomationEngine.cs`.

mod core;
mod events;
mod hard_times;
mod hooks;
mod loading;
mod overlays;
mod resume;
mod slots;

use std::fmt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use radio_audio::{AudioEngine, AudioError, MixBus, TimeSpan};
use radio_contracts::{CuePointsDto, DateTime, VoiceOverlayDto};

use self::core::{Core, duration, first_pending};
use self::resume::Restart;
use self::slots::{OVERLAY_CUT_FADE, Slot, SlotState};
use crate::clock::{Clock, DateTimeSpans};
use crate::event::Event;
use crate::playlist_edit_rules::PlaylistEditContext;
use crate::playlist_model::{BacktimingResult, EntryRef, EntryStatus, Playlist, PlayoutMode};
use crate::sync::{join_timeout, lock, spawn};

pub use events::{
    AutomationIncident, AutomationOptions, AutomationSnapshot, CommandRunner, EntryEvent, EntryEventKind, GapFill, GapFillRequest,
    GapFiller, OverlayEvent,
};

/// Moteur d'automation : enchaine la playlist sur les players d'un bus selon le mode.
///  - AUTO   : enchainement au segue (a l'echantillon pres via `arm_next`), heures fixes, reprise apres trou ;
///  - ASSIST : le suivant est charge, l'animateur declenche ([`play_next`](Self::play_next)) ; les heures fixes tirent quand meme (option) ;
///  - LIVE   : rien d'automatique.
///
/// Heures fixes (complement ADR-0011 du 2026-09-27) : la prochaine heure fixe en attente est prechargee dans un player 30 s avant (au besoin en liberant un player precharge), part a
/// l'heure exacte (reveil precis de la boucle), et rien de ce qui la suit dans la liste ne part avant elle en AUTO ; un trou avant elle est comble par un bouche-trou
/// ([`GapFiller`]) ; a l'heure, ce qui reste devant elle est saute (sauf insertions a la main, qui passent apres).
///
/// Duree d'antenne (complement ADR-0011 du 2026-09-29) : le suivant part au point donne par [`air_time`](crate::air_time) (segue, sinon cue-out), la meme mesure que le generateur ;
/// un segue passe sans suivant pret (players occupes par des fins en fondu, heure souple a venir) fait partir le suivant des qu'il le peut, jamais a la fin de la ligne.
///
/// Bascule de mode a chaud, sans toucher a l'audio en cours. Une boucle unique (thread dedie, 20 ms) possede tout l'etat ; les commandes publiques sont mises en file. Jamais d'appel
/// bloquant vers l'audio. Une commande que le moteur audio refuse arrete le tour en cours et devient un incident « automation ».
///
/// Les evenements sont leves sur la boucle, hors verrou : un abonne peut lire le moteur et la playlist et envoyer des commandes. Laisser tomber le moteur l'arrete et rend ses
/// players au moteur audio (`Dispose` en C#).
pub struct AutomationEngine {
    core: Arc<Core>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl AutomationEngine {
    /// Coupure d'une voix posee quand son hote part avant l'heure (stop, saut, fondu, PLAY NEXT, heure fixe).
    pub const OVERLAY_CUT_FADE: TimeSpan = OVERLAY_CUT_FADE;
    /// Note d'une ligne passee pendant un arret du serveur, pendant que la suite continuait sur le flux de secours (complement ADR-0051 du 2026-11-08).
    pub const PASSED_DURING_STOP_NOTE: &str = resume::PASSED_DURING_STOP_NOTE;

    /// En AUTO, a l'arret.
    pub fn new(
        audio: Arc<AudioEngine>,
        bus: Arc<MixBus>,
        playlist: Arc<Playlist>,
        clock: Arc<dyn Clock>,
        options: AutomationOptions,
    ) -> Self {
        AutomationEngine {
            core: Arc::new(Core::new(audio, bus, playlist, clock, options)),
            thread: Mutex::new(None),
        }
    }

    pub fn playlist(&self) -> &Arc<Playlist> {
        &self.core.playlist
    }

    pub fn is_running(&self) -> bool {
        self.core.running.load(Ordering::Acquire)
    }

    /// Executeur des lignes « Commande » ; `None` = ces lignes sont sautees avec un incident.
    pub fn set_command_runner(&self, runner: Option<CommandRunner>) {
        *lock(&self.core.command_runner) = runner;
    }

    /// Source des bouche-trous ; `None` = pas de bouche-trou, le trou reste un silence.
    pub fn set_gap_filler(&self, filler: Option<GapFiller>) {
        *lock(&self.core.gap_filler) = filler;
    }

    pub fn mode(&self) -> PlayoutMode {
        self.core.mode()
    }

    /// Leve [`mode_changed`](Self::mode_changed) sur le thread appelant, meme si le mode est deja celui-la.
    pub fn set_mode(&self, mode: PlayoutMode) {
        self.core.mode.store(mode.value(), Ordering::Release);
        tracing::info!("Mode {mode}");
        self.core.mode_changed.raise(&mode);
    }

    pub fn entry_event(&self) -> &Event<EntryEvent> {
        &self.core.entry_event
    }

    /// Voix posees pendant une ligne : depart, fin, coupure (as-run). Leve sur la boucle du moteur.
    pub fn overlay_event(&self) -> &Event<OverlayEvent> {
        &self.core.overlay_event
    }

    pub fn incident(&self) -> &Event<AutomationIncident> {
        &self.core.incident
    }

    pub fn mode_changed(&self) -> &Event<PlayoutMode> {
        &self.core.mode_changed
    }

    /// La ligne a l'antenne, partagee avec la playlist.
    pub fn current(&self) -> Option<EntryRef> {
        lock(&self.core.current).clone()
    }

    pub fn current_remaining(&self) -> TimeSpan {
        self.core.current_remaining()
    }

    pub fn current_position(&self) -> TimeSpan {
        TimeSpan::from_ticks(self.core.current_position.load(Ordering::Acquire))
    }

    /// Cretes lineaires (0..1+) gauche et droite du player a l'antenne, rafraichies a chaque tour : alimentent les vumetres des decks.
    pub fn current_peaks(&self) -> (f32, f32) {
        let peaks = self.core.peaks.load(Ordering::Relaxed);
        (f32::from_bits((peaks >> 32) as u32), f32::from_bits(peaks as u32))
    }

    pub fn last_backtiming(&self) -> Arc<BacktimingResult> {
        lock(&self.core.backtiming).clone()
    }

    pub fn snapshot(&self) -> AutomationSnapshot {
        let entries = self.core.playlist.snapshot();
        let slots = self.core.slots();
        let backtiming = self.last_backtiming();
        AutomationSnapshot {
            mode: self.mode(),
            is_running: self.is_running(),
            current: self.current().map(|e| e.snapshot()),
            current_remaining: self.current_remaining(),
            current_position: self.current_position(),
            next: entries.iter().find(|e| e.is_pending()).cloned(),
            entries,
            conflicts: backtiming.conflicts.clone(),
            offset_from_schedule: backtiming.offset_from_schedule,
            slot_entries: (!slots.is_empty()).then(|| slots.iter().map(|s| s.entry_id()).collect()),
        }
    }

    // ------------------------------------------------------------------
    // Cycle de vie
    // ------------------------------------------------------------------

    /// Sans effet si le moteur tourne deja. Echoue si le bus n'a plus de place pour ses players.
    pub fn start(&self) -> Result<(), AudioError> {
        let mut thread = lock(&self.thread);
        if self.is_running() {
            return Ok(());
        }
        self.create_slots()?;
        self.core.running.store(true, Ordering::Release);
        let core = self.core.clone();
        *thread = Some(spawn("Automation", true, move || core.run()));
        Ok(())
    }

    fn create_slots(&self) -> Result<(), AudioError> {
        if !self.core.slots().is_empty() {
            return Ok(());
        }
        let options = &self.core.options;
        let mut slots = Vec::with_capacity(options.player_count);
        for i in 0..options.player_count {
            let bus = if options.player_buses.is_empty() {
                &self.core.bus
            } else {
                &options.player_buses[i % options.player_buses.len()]
            };
            slots.push(Arc::new(Slot::new(self.core.audio.create_player(bus)?, bus.clone())));
        }
        *lock(&self.core.slots) = Arc::new(slots);
        Ok(())
    }

    /// Simulation (tests, rejeu d'une heure sur horloge manuelle) : les players sont crees mais aucune boucle ne tourne ; l'appelant fait avancer le moteur tour par tour avec
    /// [`step`](Self::step), entre deux blocs audio qu'il rend lui-meme.
    pub fn start_stepped(&self) -> Result<(), AudioError> {
        if !self.is_running() {
            self.create_slots()?;
            self.core.running.store(true, Ordering::Release);
        }
        Ok(())
    }

    /// Un tour de boucle (evenements audio, commandes, decision), sur le thread appelant. Simulation seulement.
    pub fn step(&self) {
        self.core.run_once();
    }

    /// Simulation : attend que la reponse a une demande de bouche-trou soit dans la file, pour que le tour suivant la lise quel que soit l'ordonnancement des threads. Faux si le
    /// delai est passe.
    pub fn wait_gap_filler(&self, timeout: Duration) -> bool {
        let start = Instant::now();
        while self.core.filler_pending.load(Ordering::Acquire) && !self.core.has_commands() {
            if start.elapsed() > timeout {
                return false;
            }
            std::thread::yield_now();
        }
        true
    }

    /// Arrete le moteur. La ligne a l'antenne n'est pas marquee jouee : elle garde sa position exacte et l'instant de l'arret (`air_anchor_utc`, `air_stopped_at_utc`) pour reprendre
    /// au redemarrage ([`resume_after_restart`](Self::resume_after_restart)) ; ce qui finissait (fondu demande, segue passe) est termine avec son as-run.
    pub fn stop(&self) {
        let thread = {
            let mut thread = lock(&self.thread);
            if !self.core.running.swap(false, Ordering::AcqRel) {
                return;
            }
            thread.take()
        };
        if let Some(thread) = thread {
            join_timeout(thread, Duration::from_secs(2));
        }
        self.capture_at_stop(self.core.clock.utc_now());
        for slot in self.core.slots().iter() {
            quietly(slot.player.stop());
            slot.player.arm_overlay(None);
            slot.player.arm_duck(None);
            slot.write(|s| {
                *s = SlotState {
                    cut_requested: s.cut_requested,
                    segue_missed: s.segue_missed,
                    start_offset: s.start_offset,
                    ..Default::default()
                };
            });
        }
        for voice in self.core.voices() {
            quietly(voice.player.stop());
            voice.free();
        }
    }

    /// Etat d'antenne a l'arret du moteur (complement ADR-0008 du 2026-10-03), boucle arretee, players encore en lecture :
    ///  - la ligne a l'antenne reste « a l'antenne » avec sa position exacte (ancre = maintenant - position) et l'instant de l'arret : au redemarrage elle reprend la ou elle en etait,
    ///    plus la duree de l'arret ;
    ///  - une ligne en fin de vie (fondu demande par l'operateur ou une heure fixe, segue deja passe) est terminee maintenant (as-run) : elle ne doit pas revenir au redemarrage ;
    ///  - un depart pas encore confirme par le thread audio redevient en attente (rien n'est sorti) ;
    ///  - une voix posee qui parlait est coupee par l'arret (as-run de la voix).
    fn capture_at_stop(&self, now: DateTime) {
        let slots = self.core.slots();
        // Une reprise pas encore partie est laissee : l'ancre et l'arret precedents restent valables.
        let on_air = |s: &Slot| {
            s.on_air()
                .filter(|e| e.status() == EntryStatus::Playing && !s.read(|s| s.restart_start))
        };
        let mut ended = Vec::new();
        if slots.iter().any(|s| on_air(s).is_some()) {
            self.core.playlist.mutate(|_| {
                for slot in slots.iter() {
                    let Some(entry) = on_air(slot) else { continue };
                    if entry.started_at_utc().is_none() {
                        entry.set_status(EntryStatus::Queued);
                        continue;
                    }
                    let position = slot.position();
                    let cut = slot.cut_requested();
                    if cut || slot.remaining_to_segue(&entry) <= TimeSpan::ZERO {
                        entry.update(|e| {
                            e.status = EntryStatus::Played;
                            e.ended_at_utc = Some(now);
                        });
                        let (gap, note) = slot.read(|s| (s.resume_gap, s.resume_note.clone()));
                        ended.push(EntryEvent {
                            kind: if cut { EntryEventKind::Cut } else { EntryEventKind::Ended },
                            entry: entry.snapshot(),
                            at_utc: now,
                            played: (position - gap).max(TimeSpan::ZERO),
                            note,
                        });
                    } else {
                        entry.update(|e| {
                            e.air_anchor_utc = Some(now.minus(position));
                            e.air_stopped_at_utc = Some(now);
                        });
                        tracing::info!(
                            "Arret du moteur : {entry} a {}, il reprendra a cette position au redemarrage",
                            duration(position)
                        );
                    }
                }
            });
        }
        let voices = self.core.voices().into_iter().filter_map(|voice| {
            let (line, started) = voice.read(|v| v.line.clone().zip(v.started_at_utc))?;
            Some(OverlayEvent {
                kind: EntryEventKind::Cut,
                host: line.entry.snapshot(),
                overlay: line.overlay.as_ref().clone(),
                at_utc: now,
                started_at_utc: Some(started),
                played: voice.player.position(),
            })
        });
        let voices: Vec<OverlayEvent> = voices.collect();
        for event in &ended {
            self.core.entry_event.raise(event);
        }
        for event in &voices {
            self.core.overlay_event.raise(event);
        }
    }

    // ------------------------------------------------------------------
    // Commandes (depuis tout thread, executees par la boucle)
    // ------------------------------------------------------------------

    pub fn play_next(&self) {
        self.core
            .enqueue(|core, brain| core.start_next_now(brain, Some(core.options.hard_fade), "PlayNext"));
    }

    /// Fondu de tout ce qui joue ; 3 s sans duree donnee.
    pub fn fade_current(&self, fade: Option<TimeSpan>) {
        self.core.enqueue(move |core, brain| core.fade_current(brain, fade));
    }

    pub fn stop_all(&self) {
        self.core.enqueue(|core, brain| core.fade_all_playing(brain, TimeSpan::ZERO));
    }

    /// STOP d'un deck : coupe sec cette ligne seulement (sans effet si elle n'est pas a l'antenne). En ASSIST / LIVE rien ne repart tout seul.
    pub fn stop_entry(&self, entry_id: i64) {
        self.core
            .enqueue(move |core, brain| core.cut_entry(brain, entry_id, Some(TimeSpan::ZERO)));
    }

    /// FADE d'un deck : fondu de sortie de cette ligne seulement (3 s sans duree donnee), meme regle qu'un fondu general pour la suite.
    pub fn fade_entry(&self, entry_id: i64, fade: Option<TimeSpan>) {
        self.core.enqueue(move |core, brain| core.cut_entry(brain, entry_id, fade));
    }

    /// Pause de l'antenne (ASSIST / LIVE) : les players demarres se figent a l'echantillon, le reste ne bouge plus.
    pub fn pause(&self) {
        self.core.enqueue(|core, _| core.pause());
    }

    /// Reprise apres pause, la ou la lecture s'etait arretee.
    pub fn resume_paused(&self) {
        self.core.enqueue(|core, _| core.resume_paused());
    }

    pub fn is_paused(&self) -> bool {
        self.core.paused.load(Ordering::Acquire)
    }

    /// Gain utilisateur (fader de deck) applique au player qui tient cet element ; remis a 0 dB au chargement suivant.
    pub fn set_gain(&self, entry_id: i64, linear: f32) {
        self.core.enqueue(move |core, _| match core.slot_of(entry_id) {
            Some(slot) => slot.player.set_gain(linear.clamp(0.0, 4.0)),
            None => Ok(()),
        });
    }

    pub fn skip_next(&self) {
        self.core.enqueue(|core, _| match core.playlist.with(|list| first_pending(list)) {
            Some(next) => core.mark_skipped(&next, "sauté par l'opérateur", "playlist"),
            None => Ok(()),
        });
    }

    /// Reprise d'antenne a l'heure courante (reprise serveur apres perte ou rendu d'un studio, reprise de secours, commande Resume) : les elements deja depasses sont sautes,
    /// l'element theoriquement a l'antenne demarre a la bonne position, avec fondu (1 s sans duree donnee). `continue_on_air` (reprise du serveur apres un studio, complement ADR-0008 du
    /// 2026-10-03) : si ce moteur joue deja une ligne (la veille chaude suit la playlist), elle continue telle quelle et rien ne part par-dessus.
    pub fn resume_at_current_time(&self, fade_in: Option<TimeSpan>, continue_on_air: bool) {
        self.core
            .enqueue(move |core, brain| core.resume(brain, fade_in.unwrap_or(DEFAULT_RESUME_FADE), continue_on_air, None));
    }

    /// Premiere prise d'antenne apres un redemarrage du processus (complement ADR-0008 du 2026-10-03) : la ligne qui etait a l'antenne (statut Playing dans la playlist rechargee)
    /// reprend a sa position si c'est encore possible, sinon reprise a l'heure courante habituelle. `last_alive_utc` : dernier signe de vie connu du processus precedent (bail du
    /// verrou) quand il ne s'est pas arrete proprement ; sert a mesurer l'arret. `schedule_continued` (complement ADR-0051 du 2026-11-08) : pendant l'arret, la suite a continue
    /// ailleurs (flux de secours) ; si la ligne interrompue ne reprend pas, la suite est projetee depuis son segue et non depuis maintenant : l'antenne reprend la ou elle en est, sans
    /// rejouer ce qui est passe pendant l'arret. Faux : la suite part de maintenant (regle d'avant, personne n'a rien entendu).
    pub fn resume_after_restart(&self, last_alive_utc: Option<DateTime>, fade_in: Option<TimeSpan>, schedule_continued: bool) {
        self.core.enqueue(move |core, brain| {
            let segue_at = match core.resume_interrupted(brain, last_alive_utc, schedule_continued)? {
                Restart::Resumed => return Ok(()),
                Restart::NotResumed(segue_at) => segue_at,
            };
            let from = schedule_continued.then(|| segue_at.unwrap_or_else(|| core.clock.utc_now()));
            core.resume(brain, fade_in.unwrap_or(DEFAULT_RESUME_FADE), true, from)
        });
    }

    // ------------------------------------------------------------------
    // Gestes sur la playlist
    // ------------------------------------------------------------------

    /// Pose, deplace ou retire (`None`) a chaud la voix posee pendant une ligne de la playlist. En attente : la playlist seule (la voix est prechargee avec la ligne) ; prechargee : la
    /// voix est rechargee ; a l'antenne : acceptee tant que la voix n'est pas partie et que la ligne n'a pas atteint le debut de la baisse ; une voix qui parle ne se deplace pas,
    /// mais se retire (coupee en 300 ms, l'hote remonte). `Err` = motif du refus (phrase d'operateur).
    pub fn update_overlay(&self, entry_id: i64, overlay: Option<&VoiceOverlayDto>) -> Result<(), String> {
        self.core.update_overlay(entry_id, overlay)
    }

    /// Applique des marqueurs revises a une ligne (editeur de mix) : en attente = playlist seule ; deja chargee dans un player mais pas partie = rechargee avec les nouveaux marqueurs ; a
    /// l'antenne = seuls le segue et le fondu de sortie bougent, a chaud, sans coupure. `Err` = motif du refus.
    pub fn update_cues(&self, entry_id: i64, cues: &CuePointsDto, fade_out_ms: Option<i32>) -> Result<(), String> {
        let without_loop = lock(&self.thread).is_none();
        self.core.update_cues(entry_id, cues, fade_out_ms, without_loop)
    }

    /// Vrai si la ligne est deja engagee a l'antenne (complement ADR-0008 du 2026-11-15) : son player est parti (depart demande, pas encore confirme), ou il est arme derriere un
    /// player qui s'eteint en fondu, dont l'enchainement est passe ou tombe dans moins de 300 ms : le thread audio peut la lancer a tout instant, la retirer ou passer devant elle
    /// couperait l'enchainement. Lisible depuis tout thread : la boucle reste seule a ecrire.
    pub fn is_committed(&self, entry_id: i64) -> bool {
        self.core.is_committed(entry_id)
    }

    /// Etat de l'antenne pour juger un geste d'operateur sur la playlist ([`playlist_edit_rules`](crate::playlist_edit_rules)). Rien a l'antenne en AUTO une fois lancee, boucle en
    /// marche : le suivant part au prochain tour (reste nul), il est donc protege. En pause, rien n'enchaine (REPRENDRE est verrouille en AUTO). Les heures fixes ne comptent que si le
    /// moteur les tire.
    pub fn edit_context(&self) -> PlaylistEditContext {
        let mode = self.mode();
        let live = self.is_running() && self.core.ever_started();
        let chains = live && mode == PlayoutMode::Auto;
        let on_air_remaining = if self.current().is_some() {
            Some(self.current_remaining())
        } else {
            chains.then_some(TimeSpan::ZERO)
        };
        let core = self.core.clone();
        PlaylistEditContext {
            now_utc: self.core.clock.utc_now(),
            on_air_remaining,
            auto_chain: chains && !self.is_paused(),
            hard_times_fire: live && self.core.hards_fire(mode),
            is_committed: Some(Arc::new(move |id| core.is_committed(id))),
        }
    }
}

const DEFAULT_RESUME_FADE: TimeSpan = TimeSpan::from_secs(1);

/// Un arret va jusqu'au bout meme si le moteur audio, deja ferme, refuse une commande.
fn quietly(result: Result<(), AudioError>) {
    if let Err(error) = result {
        tracing::warn!("Arret du moteur d'automation : {error}");
    }
}

impl Drop for AutomationEngine {
    fn drop(&mut self) {
        self.stop();
        self.core.audio_events.dispose();
        // Le moteur audio survit a ce moteur d'automation (studio local rouvert) : ses players resservent.
        let slots = std::mem::take(&mut *lock(&self.core.slots));
        for slot in slots.iter() {
            quietly(self.core.audio.release_player(&slot.player, &slot.bus));
        }
        for voice in std::mem::take(&mut *lock(&self.core.voices)) {
            quietly(self.core.audio.release_player(&voice.player, &voice.bus));
        }
    }
}

impl fmt::Debug for AutomationEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AutomationEngine")
            .field("mode", &self.mode())
            .field("is_running", &self.is_running())
            .field("current", &self.current())
            .finish_non_exhaustive()
    }
}
