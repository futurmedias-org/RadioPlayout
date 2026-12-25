//! Etat du moteur et boucle : evenements audio, commandes, tour de decision.

use std::any::Any;
use std::collections::{HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use radio_audio::{
    AudioEngine, AudioError, AudioEvent, AudioEventKind, AudioEventSubscription, FadeCurve, MixBus, PlayerItem, TimeSpan, stopwatch,
};
use radio_contracts::{DateTime, DateTimeKind};

use super::events::{AutomationIncident, AutomationOptions, CommandRunner, EntryEvent, EntryEventKind, GapFiller, OverlayEvent};
use super::hooks::HookRenderTask;
use super::slots::{OverlayVoice, Slot, air_before_segue, is_more_on_air};
use crate::backtiming::{self, BacktimingOptions};
use crate::clock::{Clock, DateTimeSpans};
use crate::event::Event;
use crate::playlist_model::{BacktimingResult, EntryRef, EntryStatus, EntryTiming, Playlist, PlaylistEntry, PlayoutMode};
use crate::sync::lock;

/// Duree d'un fondu demande sans duree.
const DEFAULT_FADE: TimeSpan = TimeSpan::from_secs(3);
/// Resolution par defaut du minuteur Windows.
const SPIN_MARGIN: TimeSpan = TimeSpan::from_millis(16);

pub(super) type Command = Box<dyn FnOnce(&Arc<Core>, &mut Brain) -> Result<(), AudioError> + Send>;

/// Tout le moteur, partage entre la boucle et ses appelants. Aucun verrou n'est tenu pendant un evenement, sauf celui de [`Brain`], que seule la boucle prend.
pub(super) struct Core {
    pub audio: Arc<AudioEngine>,
    pub audio_events: AudioEventSubscription,
    pub bus: Arc<MixBus>,
    pub playlist: Arc<Playlist>,
    pub clock: Arc<dyn Clock>,
    pub options: AutomationOptions,

    commands: Mutex<VecDeque<Command>>,
    pub brain: Mutex<Brain>,
    /// Vide avant `start` et apres `dispose` ; fixe entre les deux.
    pub slots: Mutex<Arc<Vec<Arc<Slot>>>>,
    /// Reserve de players de voix, crees a la demande par la boucle.
    pub voices: Mutex<Vec<Arc<OverlayVoice>>>,

    pub mode: AtomicI32,
    pub running: AtomicBool,
    /// Tant que rien n'a demarre (PlayNext / Resume), l'AUTO ne part pas tout seul.
    pub ever_started: AtomicBool,
    pub paused: AtomicBool,
    pub current: Mutex<Option<EntryRef>>,
    pub current_remaining: AtomicI64,
    pub current_position: AtomicI64,
    /// Cretes gauche et droite, 32 bits chacune.
    pub peaks: AtomicU64,
    pub backtiming: Mutex<Arc<BacktimingResult>>,
    /// Demande de bouche-trou en cours (une a la fois), jusqu'a ce que la boucle ait lu sa reponse.
    pub filler_pending: AtomicBool,

    pub command_runner: Mutex<Option<CommandRunner>>,
    pub gap_filler: Mutex<Option<GapFiller>>,
    pub entry_event: Event<EntryEvent>,
    pub overlay_event: Event<OverlayEvent>,
    pub incident: Event<AutomationIncident>,
    pub mode_changed: Event<PlayoutMode>,
}

/// Ce que la boucle est seule a connaitre.
#[derive(Default)]
pub(super) struct Brain {
    pub reported_missing: HashSet<i64>,
    pub reported_missing_overlay: HashSet<i64>,
    last_backtiming: Option<(i32, DateTime)>,
    last_underrun_report: Option<DateTime>,
    /// Voix chargees depuis le debut : numero de la derniere.
    pub voices_loaded: i64,
    /// Prochaine heure fixe a tirer : la boucle se reveille a l'instant exact.
    wake_at_utc: Option<DateTime>,
    /// Demandes de bouche-trou servies par heure fixe.
    pub fillers_for: HashMap<i64, i32>,
    /// Heures fixes pour lesquelles la source n'a rien donne.
    pub filler_exhausted: HashSet<i64>,
    pub hook_renders: HashMap<i64, Arc<HookRenderTask>>,
    /// Commandes a heure fixe gardees pour leur heure par une reprise dans la suite continuee : ni le depart de la ligne reprise, ni une commande en tete ne les lancent avant
    /// (leur tour est passe pendant l'arret).
    pub commands_at_their_time: HashSet<i64>,
}

pub(super) fn ms(value: i32) -> TimeSpan {
    TimeSpan::from_millis(value.into())
}

/// Instant reel du depart : horodatage du thread audio ramene sur l'horloge du moteur (pas l'instant ou la boucle lit l'evenement).
pub(super) fn started_at(event: &AudioEvent, now: DateTime) -> DateTime {
    let lag = stopwatch::elapsed(event.timestamp_ticks);
    if lag > TimeSpan::ZERO && lag < TimeSpan::from_secs(2) {
        now.minus(lag)
    } else {
        now
    }
}

/// Duree lisible : « 2:13 », « 39:40 », « 1:05:00 ».
pub(super) fn duration(d: TimeSpan) -> String {
    let s = d.ticks().max(0) / TimeSpan::TICKS_PER_SECOND;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub(super) fn first_pending(list: &[EntryRef]) -> Option<EntryRef> {
    list.iter().find(|e| e.is_pending()).cloned()
}

/// Prochaine heure fixe en attente, commandes a part (elles ne prennent jamais l'antenne).
pub(super) fn is_hard_gate(e: &PlaylistEntry) -> bool {
    e.is_pending() && e.timing == EntryTiming::Hard && e.fixed_time_utc.is_some() && !e.is_command()
}

/// Heure avant laquelle l'element ne doit pas partir tout seul (heure fixe ou souple pas encore atteinte), sinon `None`.
pub(super) fn not_yet_due(entry: &EntryRef, now: DateTime) -> Option<DateTime> {
    let at = entry.with(|e| match e.timing {
        EntryTiming::Hard => e.hard_start_utc(),
        EntryTiming::Soft => e.fixed_time_utc,
        _ => None,
    });
    at.filter(|at| now < *at)
}

/// Element a charger, `elapsed` apres son cue-in. Toujours un point de depart du suivant : le thread audio enchaine a l'echantillon pres, meme sans segue explicite (= cue-out).
pub(super) fn player_item(e: &PlaylistEntry, elapsed: TimeSpan) -> PlayerItem {
    let c = &e.cues;
    let fade = if c.segue_ms.is_none() { 0 } else { e.fade_out_ms };
    let looped = e.has_loop();
    PlayerItem {
        gain_db: c.gain_db,
        tag: e.id,
        // Un tapis en boucle reste en boucle a la reprise : c'est l'operateur (ou une heure fixe) qui enchaine (ADR-0019).
        loop_in: c.loop_in_ms.filter(|_| looped).map(ms),
        loop_out: c.loop_out_ms.filter(|_| looped).map(ms),
        ..PlayerItem::new(
            e.file_path.clone(),
            ms(c.cue_in_ms) + elapsed,
            c.cue_out_ms.map(ms),
            Some(ms(e.next_start_ms())),
            ms(fade),
        )
    }
}

fn panic_text(panic: &(dyn Any + Send)) -> &str {
    let text = panic.downcast_ref::<String>().map(String::as_str);
    text.or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("erreur inattendue")
}

impl Core {
    pub fn new(
        audio: Arc<AudioEngine>,
        bus: Arc<MixBus>,
        playlist: Arc<Playlist>,
        clock: Arc<dyn Clock>,
        options: AutomationOptions,
    ) -> Self {
        Core {
            audio_events: audio.subscribe_events(),
            audio,
            bus,
            playlist,
            clock,
            options,
            commands: Mutex::default(),
            brain: Mutex::default(),
            slots: Mutex::default(),
            voices: Mutex::default(),
            mode: AtomicI32::new(PlayoutMode::Auto.value()),
            running: AtomicBool::new(false),
            ever_started: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            current: Mutex::new(None),
            current_remaining: AtomicI64::new(0),
            current_position: AtomicI64::new(0),
            peaks: AtomicU64::new(0),
            backtiming: Mutex::default(),
            filler_pending: AtomicBool::new(false),
            command_runner: Mutex::new(None),
            gap_filler: Mutex::new(None),
            entry_event: Event::new(),
            overlay_event: Event::new(),
            incident: Event::new(),
            mode_changed: Event::new(),
        }
    }

    pub fn mode(&self) -> PlayoutMode {
        PlayoutMode::from_value(self.mode.load(Ordering::Acquire))
    }

    pub fn ever_started(&self) -> bool {
        self.ever_started.load(Ordering::Acquire)
    }

    pub fn mark_started(&self) {
        self.ever_started.store(true, Ordering::Release);
    }

    pub fn current_remaining(&self) -> TimeSpan {
        TimeSpan::from_ticks(self.current_remaining.load(Ordering::Acquire))
    }

    pub fn slots(&self) -> Arc<Vec<Arc<Slot>>> {
        lock(&self.slots).clone()
    }

    pub fn slot_of(&self, entry_id: i64) -> Option<Arc<Slot>> {
        self.slots().iter().find(|s| s.holds(entry_id)).cloned()
    }

    pub fn voices(&self) -> Vec<Arc<OverlayVoice>> {
        lock(&self.voices).clone()
    }

    pub fn backtiming_options(&self) -> BacktimingOptions {
        BacktimingOptions {
            time_zone: self.options.time_zone,
            ..Default::default()
        }
    }

    pub fn enqueue(&self, command: impl FnOnce(&Arc<Core>, &mut Brain) -> Result<(), AudioError> + Send + 'static) {
        lock(&self.commands).push_back(Box::new(command));
    }

    pub fn has_commands(&self) -> bool {
        !lock(&self.commands).is_empty()
    }

    pub fn raise_incident(&self, kind: &str, message: String, entry_id: Option<i64>) {
        tracing::warn!("Incident {kind} : {message}");
        self.incident.raise(&AutomationIncident {
            at_utc: self.clock.utc_now(),
            kind: kind.to_owned(),
            message,
            entry_id,
        });
    }

    pub fn raise_entry(&self, kind: EntryEventKind, entry: &EntryRef, at_utc: DateTime, played: TimeSpan, note: Option<String>) {
        self.entry_event.raise(&EntryEvent {
            kind,
            entry: entry.snapshot(),
            at_utc,
            played,
            note,
        });
    }

    /// Heure locale de la station (fuseau des options) : « HH:mm » a la minute ronde, sinon « HH:mm:ss ».
    pub fn hm(&self, utc: Option<DateTime>) -> String {
        let Some(utc) = utc else { return "?".to_owned() };
        let local = utc.with_kind(DateTimeKind::Utc).in_zone(self.options.time_zone);
        let whole = local.time_of_day_ticks() % (60 * TimeSpan::TICKS_PER_SECOND) < TimeSpan::TICKS_PER_MILLISECOND;
        local.naive().format(if whole { "%H:%M" } else { "%H:%M:%S" }).to_string()
    }

    pub fn file_is_missing(&self, entry: &EntryRef) -> bool {
        self.options.check_files_exist && entry.with(|e| !e.is_stream() && !Path::new(&e.file_path).is_file())
    }

    // ------------------------------------------------------------------
    // Boucle
    // ------------------------------------------------------------------

    pub fn run(self: &Arc<Self>) {
        while self.running.load(Ordering::Acquire) {
            self.run_once();
            self.wait_next_tick();
        }
    }

    /// Un tour. Une erreur d'automation ne doit jamais tuer la boucle : on journalise et on continue ; ce qui restait du tour attend le suivant.
    pub fn run_once(self: &Arc<Self>) {
        let mut brain = lock(&self.brain);
        let turn = catch_unwind(AssertUnwindSafe(|| self.turn(&mut brain)));
        drop(brain);
        let message = match turn {
            Ok(Ok(())) => return,
            Ok(Err(error)) => error.to_string(),
            Err(panic) => panic_text(panic.as_ref()).to_owned(),
        };
        tracing::error!("Boucle d'automation : {message}");
        let incident = AutomationIncident {
            at_utc: self.clock.utc_now(),
            kind: "automation".to_owned(),
            message,
            entry_id: None,
        };
        self.incident.raise_guarded(&incident, "Automation");
    }

    fn turn(self: &Arc<Self>, brain: &mut Brain) -> Result<(), AudioError> {
        while let Some(event) = self.audio_events.reader().try_read() {
            self.handle_audio_event(brain, &event)?;
        }
        loop {
            let next = lock(&self.commands).pop_front();
            let Some(command) = next else { break };
            command(self, brain)?;
        }
        self.tick(brain)
    }

    /// Attente entre deux tours. Quand une heure fixe tombe avant le tour suivant (a la resolution du minuteur pres), la boucle dort jusqu'a juste avant puis attend activement
    /// l'instant exact : l'heure fixe part a moins d'une periode audio de son heure, pas jusqu'a une periode du moteur plus tard. Attente active bornee (horloge de test figee),
    /// une fois par heure fixe.
    fn wait_next_tick(&self) {
        let poll = self.options.poll;
        let limit = poll + SPIN_MARGIN;
        if let Some(at) = lock(&self.brain).wake_at_utc {
            let until = at.since(self.clock.utc_now());
            if until < limit {
                if until > SPIN_MARGIN {
                    std::thread::sleep((until - SPIN_MARGIN).to_duration());
                }
                let start = Instant::now();
                while self.clock.utc_now() < at && start.elapsed() < limit.to_duration() {
                    for _ in 0..64 {
                        std::hint::spin_loop();
                    }
                }
                return;
            }
        }
        std::thread::sleep(poll.to_duration());
    }

    fn handle_audio_event(self: &Arc<Self>, brain: &mut Brain, event: &AudioEvent) -> Result<(), AudioError> {
        if let Some(voice) = self.voices().iter().find(|v| v.player.id() == event.player_id) {
            return self.handle_overlay_event(voice, event);
        }
        let slots = self.slots();
        let Some(slot) = slots.iter().find(|s| s.player.id() == event.player_id) else {
            if event.kind == AudioEventKind::CallbackOverrun {
                self.raise_incident("audio", "dépassement du temps de rendu".to_owned(), None);
            }
            return Ok(());
        };
        let entry = slot.entry();
        let now = self.clock.utc_now();
        match event.kind {
            AudioEventKind::PlayerStarted => {
                let Some(entry) = entry else { return Ok(()) };
                // Les commandes placees entre l'element precedent et celui-ci s'executent a son depart.
                self.run_commands_before(brain, entry.id())?;
                // Reprise apres redemarrage : le depart d'origine est garde (une seule ligne d'as-run, meme cle) ; l'ancre suit le son reel.
                let resumed = slot.read(|s| s.restart_start);
                if !resumed && entry.started_at_utc().is_some() {
                    return Ok(());
                }
                let at = started_at(event, now);
                let (start_offset, note) = slot.write(|s| {
                    s.restart_start = false;
                    s.started = true;
                    (s.start_offset, s.resume_note.clone())
                });
                entry.update(|e| {
                    e.status = EntryStatus::Playing;
                    if !resumed {
                        e.started_at_utc = Some(at);
                    }
                    e.air_anchor_utc = Some(at.minus(start_offset));
                    e.air_stopped_at_utc = None;
                });
                self.mark_started();
                tracing::info!("ON AIR{} {entry}", if resumed { " (reprise apres redemarrage)" } else { "" });
                self.raise_entry(EntryEventKind::Started, &entry, at, TimeSpan::ZERO, note);
                self.playlist.touch(); // notifie les abonnes (statut, ancre : persistee avec la transition)
            }
            AudioEventKind::PlayerEnded | AudioEventKind::FadeCompleted | AudioEventKind::PlayerStopped => {
                if entry.is_none() {
                    slot.write(|s| s.started = false);
                    return Ok(());
                }
                // Fin naturelle (fin de fichier ou fondu de segue) = Ended ; fondu ou arret demande par l'operateur / une heure fixe = Cut.
                let cut = slot.cut_requested() || event.kind == AudioEventKind::PlayerStopped;
                self.finish(brain, slot, if cut { EntryEventKind::Cut } else { EntryEventKind::Ended }, now)?;
            }
            AudioEventKind::SegueReached => {
                // Segue passe sans suivant arme (data = player demarre, -1 = aucun) : pas pret (players tous occupes par des fins en fondu), ou heure souple a venir. Le suivant part
                // des qu'il le peut (tick), pas a la fin de la ligne : le temps d'antenne reste celui du plan (air_time).
                if event.data < 0 && self.mode() == PlayoutMode::Auto {
                    slot.write(|s| s.segue_missed |= s.entry.is_some() && s.started && !s.cut_requested);
                }
            }
            AudioEventKind::DecodeError => {
                // Le player a pu etre rendu et recharge pendant que l'erreur etait en route : elle dit quelle ligne elle concerne. En C#, le bon fichier charge a la place
                // passait pour illisible et etait saute ; ici le mauvais, redevenu en attente, echouera a son tour.
                let Some(entry) = entry.filter(|e| e.id() == event.data) else {
                    return Ok(());
                };
                self.raise_incident("fichier", format!("Fichier illisible : {}", entry.file_path()), Some(entry.id()));
                entry.update(|e| {
                    e.status = EntryStatus::Error;
                    e.ended_at_utc = Some(now);
                    e.note = Some("fichier illisible".to_owned());
                });
                self.raise_entry(EntryEventKind::Skipped, &entry, now, TimeSpan::ZERO, None);
                let was_on_air = slot.started();
                slot.drop_overlay()?;
                slot.clear_duck(false)?;
                slot.write(|s| {
                    s.entry = None;
                    s.started = false;
                });
                self.playlist.touch();
                if was_on_air && self.mode() == PlayoutMode::Auto {
                    self.start_next_now(brain, None, "erreur fichier")?;
                }
            }
            AudioEventKind::Underrun
                if brain
                    .last_underrun_report
                    .is_none_or(|last| now.since(last) > TimeSpan::from_secs(10)) =>
            {
                brain.last_underrun_report = Some(now);
                let id = entry.map(|e| e.id());
                self.raise_incident("audio", "sous-alimentation du player (disque ou réseau lent)".to_owned(), id);
            }
            _ => {}
        }
        Ok(())
    }

    /// La ligne du slot est finie : evenement d'as-run, slot rendu, commandes en tete.
    fn finish(self: &Arc<Self>, brain: &mut Brain, slot: &Arc<Slot>, kind: EntryEventKind, now: DateTime) -> Result<(), AudioError> {
        let Some(entry) = slot.entry() else { return Ok(()) };
        // Duree jouee = audio reellement diffuse : une ligne reprise apres redemarrage ne compte pas le trou de l'arret.
        let played = (slot.position() - slot.read(|s| s.resume_gap)).max(TimeSpan::ZERO);
        // Voix posee : fin naturelle de l'hote = la voix qui parle encore continue seule (le suivant n'est pas baisse) ; coupure = elle est coupee.
        if kind == EntryEventKind::Cut {
            slot.drop_overlay()?;
        } else {
            self.detach_overlay(slot)?;
        }
        if entry.status() != EntryStatus::Played {
            entry.update(|e| {
                e.status = EntryStatus::Played;
                e.ended_at_utc = Some(now);
            });
            self.raise_entry(kind, &entry, now, played, slot.read(|s| s.resume_note.clone()));
        }
        slot.write(|s| {
            s.entry = None;
            s.started = false;
            s.cut_requested = false;
            s.segue_missed = false;
            s.restart_start = false;
            s.resume_gap = TimeSpan::ZERO;
            s.resume_note = None;
        });
        self.playlist.touch();
        self.run_leading_commands(brain)
    }

    /// Coupe un slot demarre. Si le lecteur joue vraiment : arret sec ou fondu, la fin arrive par l'evenement PlayerStopped. Si le depart n'a pas encore ete confirme par le thread
    /// audio (chargement, pret : STOP presse juste apres PLAY, fichier lent a ouvrir), aucun evenement ne viendra et un fondu serait ignore : on annule le depart et on termine
    /// tout de suite, sinon le slot resterait fantome (ligne « a l'antenne » a 0:00, lecteur perdu, reprise apres trou impossible en AUTO).
    pub fn cut_slot(self: &Arc<Self>, brain: &mut Brain, slot: &Arc<Slot>, fade: TimeSpan) -> Result<(), AudioError> {
        // La voix posee suit son hote : coupee en 300 ms si elle parlait, jamais lancee pendant le fondu de l'hote.
        slot.drop_overlay()?;
        if !slot.is_playing() {
            slot.player.stop()?;
            return self.finish(brain, slot, EntryEventKind::Cut, self.clock.utc_now());
        }
        slot.write(|s| s.cut_requested = true);
        if fade <= TimeSpan::ZERO {
            return slot.player.stop();
        }
        slot.player.fade_out(fade, FadeCurve::Logarithmic)?;
        slot.player.arm_next(None);
        Ok(())
    }

    pub fn fade_all_playing(self: &Arc<Self>, brain: &mut Brain, fade: TimeSpan) -> Result<(), AudioError> {
        self.slots()
            .iter()
            .filter(|s| s.started())
            .try_for_each(|s| self.cut_slot(brain, s, fade))
    }

    /// Coupe la ligne donnee seulement, sans effet si elle n'est pas a l'antenne.
    pub fn cut_entry(self: &Arc<Self>, brain: &mut Brain, entry_id: i64, fade: Option<TimeSpan>) -> Result<(), AudioError> {
        let slots = self.slots();
        let mut on_air = slots.iter().filter(|s| s.started() && s.holds(entry_id));
        on_air.try_for_each(|s| self.cut_slot(brain, s, fade.unwrap_or(DEFAULT_FADE)))
    }

    pub fn fade_current(self: &Arc<Self>, brain: &mut Brain, fade: Option<TimeSpan>) -> Result<(), AudioError> {
        self.fade_all_playing(brain, fade.unwrap_or(DEFAULT_FADE))
    }

    pub fn pause(&self) -> Result<(), AudioError> {
        for slot in self.slots().iter().filter(|s| s.started() && s.is_playing()) {
            slot.player.pause()?;
        }
        // La voix posee se fige avec son hote.
        for voice in self
            .voices()
            .iter()
            .filter(|v| v.in_use() && v.player.state() == radio_audio::PlayerState::Playing)
        {
            voice.player.pause()?;
        }
        self.paused.store(true, Ordering::Release);
        Ok(())
    }

    pub fn resume_paused(&self) -> Result<(), AudioError> {
        let slots = self.slots();
        for slot in slots.iter().filter(|s| s.started()) {
            slot.player.resume()?;
        }
        for voice in self.voices().iter().filter(|v| v.in_use()) {
            voice.player.resume()?;
        }
        self.paused.store(false, Ordering::Release);
        // La pause a decale la position par rapport a l'horloge : l'ancre de reprise apres redemarrage est recalee (une transition, une ecriture).
        let now = self.clock.utc_now();
        let mut moved = false;
        for slot in slots.iter().filter(|s| !s.read(|s| s.restart_start)) {
            let Some(entry) = slot.on_air() else { continue };
            let anchor = now.minus(slot.position());
            moved |= entry.update(|e| {
                let playing = e.status == EntryStatus::Playing && e.started_at_utc.is_some();
                if playing {
                    e.air_anchor_utc = Some(anchor);
                }
                playing
            });
        }
        if moved {
            self.playlist.touch();
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Tour de decision
    // ------------------------------------------------------------------

    fn tick(self: &Arc<Self>, brain: &mut Brain) -> Result<(), AudioError> {
        let now = self.clock.utc_now();
        let mode = self.mode();
        let slots = self.slots();

        // Etat courant expose. Pendant un enchainement deux players jouent : l'element a l'antenne est celui qui entre (pas en fondu, le plus de temps avant son segue), pas celui
        // qui s'eteint (sinon « reste 0:00 » et le suivant arme sur le mauvais player).
        let on_air = self.most_on_air(&slots, |_| true);
        match &on_air {
            Some((slot, entry)) => {
                let position = slot.position();
                let remaining = (air_before_segue(entry) - position).max(TimeSpan::ZERO);
                *lock(&self.current) = Some(entry.clone());
                self.current_position.store(position.ticks(), Ordering::Release);
                self.current_remaining.store(remaining.ticks(), Ordering::Release);
                self.store_peaks(slot.player.peak_left(), slot.player.peak_right());
            }
            None => {
                *lock(&self.current) = None;
                self.current_position.store(0, Ordering::Release);
                self.current_remaining.store(0, Ordering::Release);
                self.store_peaks(0.0, 0.0);
            }
        }

        // Prochaine heure fixe en attente (ordre de la liste) : c'est la barriere. Rien de ce qui la suit ne part avant elle en AUTO, ni n'est precharge (les players servent a ce
        // qui passe avant, et a elle). Une ligne « Commande » a heure fixe n'est pas une barriere : executee a son heure, elle ne prend jamais l'antenne.
        let gate = self.playlist.with(|list| list.iter().find(|e| e.with(is_hard_gate)).cloned());
        let gate = gate.and_then(|g| g.hard_start_utc().map(|at| (g, at)));
        let hards_fire = self.hards_fire(mode);
        if self.ever_started() && hards_fire {
            let is_due = |e: &PlaylistEntry| {
                e.is_pending() && e.is_command() && e.timing == EntryTiming::Hard && e.hard_start_utc().is_some_and(|h| h <= now)
            };
            let due = self.playlist.with(|list| list.iter().find(|e| e.with(is_due)).cloned());
            if let Some(command) = due {
                self.fire_hard(brain, &command, now)?;
            }
        }

        // Prechargement des suivants dans les slots libres, jusqu'a l'heure fixe incluse.
        let gate_id = gate.as_ref().map(|(g, _)| g.id());
        let pending = self.playlist.with(|list| pending_up_to(list, gate_id, slots.len()));
        for entry in &pending {
            if slots.iter().any(|s| s.holds(entry.id())) {
                continue;
            }
            let mut free = slots.iter().find(|s| s.is_free()).cloned();
            // Insertion devant des elements deja precharges (ecran insere par InsertList, insertion en suivant) : le player precharge dont l'element passe le plus tard est libere
            // pour celui qui passe avant lui ; sinon il attendrait qu'un fondu se termine et partirait en retard sur le plan (complement ADR-0011 du 2026-09-30 : +3,4 s mesures a
            // chaque ecran).
            if free.is_none() && !entry.is_command() {
                free = self.reclaim_for(&slots, entry, &pending)?;
            }
            let Some(free) = free else { break };
            self.try_load(brain, &free, entry, false)?; // commande : jamais dans un player ; montage en cours : le slot reste libre pour le suivant
        }

        // Heure fixe prechargee au plus tard `hard_preload` avant son depart, quitte a liberer un player precharge (l'element redevient en attente).
        if let Some((hard, _)) = gate
            .as_ref()
            .filter(|(_, at)| hards_fire && now >= at.minus(self.options.hard_preload))
        {
            self.preload_hard(brain, hard)?;
        }

        // Armement du segue (AUTO seulement), heures fixes, reprise apres trou. Les lignes « Commande » ne prennent jamais l'antenne : on arme le prochain element jouable ; rien a
        // l'antenne = les commandes en tete s'executent.
        if on_air.is_none() && self.ever_started() && mode == PlayoutMode::Auto {
            self.run_leading_commands(brain)?;
        }
        // Jamais apres la barriere : c'est au plus elle.
        let next = self
            .playlist
            .with(|list| list.iter().find(|e| e.with(|e| e.is_pending() && !e.is_command())).cloned());
        let next = next.and_then(|n| slots.iter().find(|s| s.holds(n.id())).cloned().map(|s| (n, s)));

        if let Some((slot, entry)) = &on_air {
            let armed = next
                .as_ref()
                .filter(|(entry, _)| mode == PlayoutMode::Auto && !self.blocked_by_time(entry, now))
                .map(|(_, s)| s);
            let current = slot.player.armed_next();
            if current.as_ref().map(Arc::as_ptr) != armed.map(|s| Arc::as_ptr(&s.player)) {
                slot.player.arm_next(armed.map(|s| s.player.clone()));
            }
            self.update_voice_ducks(&slots, Some((slot, entry)), armed)?;
        } else {
            self.update_voice_ducks(&slots, None, None)?;
        }

        // Heure fixe due ? Tant que rien n'a ete demarre (PlayNext / Resume), le moteur reste passif : c'est la reprise qui decide quoi sauter.
        if let Some((hard, _)) = gate.as_ref().filter(|(_, at)| self.ever_started() && hards_fire && now >= *at) {
            self.fire_hard(brain, hard, now)?;
        } else if let Some((entry, slot)) = next.as_ref().filter(|_| mode == PlayoutMode::Auto) {
            // Rien a l'antenne (reprise apres trou), ou segue passe sans suivant pret : le suivant part des qu'il est du, sans attendre la fin de la ligne qui joue encore son outro
            // (sinon l'antenne prend du retard sur le plan a chaque enchainement manque).
            let ready = on_air.as_ref().is_none_or(|(s, _)| s.read(|s| s.segue_missed && !s.cut_requested));
            if ready && not_yet_due(entry, now).is_none() && self.ever_started() {
                match &on_air {
                    None => tracing::info!("Reprise apres trou : {entry}"),
                    Some((s, _)) => {
                        s.write(|s| s.segue_missed = false);
                        tracing::info!("Segue passe sans suivant pret : {entry} part des maintenant");
                    }
                }
                self.start_slot(slot, TimeSpan::ZERO)?;
            }
        }

        // Trou avant l'heure fixe : bouche-trou demande a l'avance (AUTO seulement ; en ASSIST / LIVE le silence est l'affaire de l'animateur).
        if let Some((hard, at)) = gate
            .as_ref()
            .filter(|(_, at)| now < *at && mode == PlayoutMode::Auto && self.ever_started())
        {
            self.request_filler_if_needed(brain, hard, *at, now);
        }

        // Reveil precis pour la prochaine heure fixe a tirer.
        brain.wake_at_utc = gate.map(|(_, at)| at).filter(|at| self.ever_started() && hards_fire && *at > now);

        // Backtiming (a chaque changement, sinon toutes les 500 ms).
        let version = self.playlist.version();
        if brain
            .last_backtiming
            .is_none_or(|(v, at)| v != version || now.since(at) > TimeSpan::from_millis(500))
        {
            brain.last_backtiming = Some((version, now));
            let remaining = on_air.map(|_| self.current_remaining());
            let options = self.backtiming_options();
            let result = self.playlist.with(|list| backtiming::compute(list, now, remaining, &options));
            *lock(&self.backtiming) = Arc::new(result);
        }
        Ok(())
    }

    fn store_peaks(&self, left: f32, right: f32) {
        self.peaks
            .store(u64::from(left.to_bits()) << 32 | u64::from(right.to_bits()), Ordering::Relaxed);
    }

    pub fn hards_fire(&self, mode: PlayoutMode) -> bool {
        mode == PlayoutMode::Auto || (mode == PlayoutMode::Assist && self.options.hard_times_fire_in_assist)
    }

    /// Le slot demarre qui tient vraiment l'antenne, parmi ceux que `keep` garde.
    pub fn most_on_air(&self, slots: &[Arc<Slot>], keep: impl Fn(&Slot) -> bool) -> Option<(Arc<Slot>, EntryRef)> {
        let started = slots.iter().filter_map(|s| Some((s, s.on_air()?)));
        let best = started.filter(|(s, _)| keep(s)).reduce(|best, other| {
            if is_more_on_air((other.0, &other.1), (best.0, &best.1)) {
                other
            } else {
                best
            }
        });
        best.map(|(slot, entry)| (slot.clone(), entry))
    }

    fn blocked_by_time(&self, entry: &EntryRef, now: DateTime) -> bool {
        entry.with(|e| match e.timing {
            EntryTiming::Hard => true,
            EntryTiming::Soft => e.fixed_time_utc.is_some_and(|soft| soft > now.plus(self.current_remaining())),
            _ => false,
        })
    }
}

/// Lignes en attente dans l'ordre, jusqu'a la barriere incluse (toutes s'il n'y en a pas), `max` au plus.
fn pending_up_to(list: &[EntryRef], gate: Option<i64>, max: usize) -> Vec<EntryRef> {
    let mut found = Vec::with_capacity(max);
    for entry in list.iter().filter(|e| e.is_pending()).take(max) {
        found.push(entry.clone());
        if gate == Some(entry.id()) {
            break;
        }
    }
    found
}
