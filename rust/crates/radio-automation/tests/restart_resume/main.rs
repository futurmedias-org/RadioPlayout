//! Reprise apres redemarrage (complement ADR-0008 du 2026-10-03, staging du 01/10 : chaque redemarrage du service sautait le titre a l'antenne). Un « processus » = un moteur audio et un
//! moteur d'automation sur une playlist rechargee comme le fait le magasin du serveur (precharge → en attente, a l'antenne → reste a l'antenne). L'arret se simule par un saut de l'horloge du
//! moteur ([`ShiftedClock`]). Arret propre = `stop` puis etat de la playlist ; arret brutal = etat de la playlist a l'instant du kill (ce que la base a recu a la derniere transition), sans
//! `stop`.
//!
//! Portage de `RestartResumeTests`. Les attentes sont larges (150 ms et plus) : ces tests tournent en parallele entre eux, dans leur propre binaire.

#[macro_use]
#[path = "../common/mod.rs"]
mod common;

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{AudioDecoder, AudioDecoderFactory, AudioError, AudioFormat, TimeSpan};
use radio_automation::EntryEventKind::{Cut, Ended, Interrupted, Started};
use radio_automation::*;
use radio_contracts::{DateTime, ItemKind};
use regex::Regex;

use common::{Observed, ShiftedClock, Studio, assert_contains, at, item, ms, options, secs, sleep_ms, wait_until};

const PASSED: &str = "passé pendant l'arrêt (flux de secours)";

/// Un processus serveur : moteur audio propre, automation sur la playlist donnee, evenements collectes.
struct Proc {
    engine: Observed,
    studio: Studio,
}

impl Proc {
    fn new(clock: &Arc<ShiftedClock>, playlist: Arc<Playlist>) -> Self {
        Proc::with(clock, playlist, false, Arc::new(SyntheticDecoderFactory::new()))
    }

    fn with(clock: &Arc<ShiftedClock>, playlist: Arc<Playlist>, check_files_exist: bool, decoders: Arc<dyn AudioDecoderFactory>) -> Self {
        let mut studio = Studio::with(10, decoders);
        studio.playlist = playlist;
        let options = AutomationOptions {
            hard_fade: ms(100),
            check_files_exist,
            ..options(3)
        };
        let engine = studio.engine_on(clock.clone(), PlayoutMode::Auto, options);
        engine.start().unwrap();
        Proc { engine, studio }
    }

    /// Reprise apres redemarrage, avec ou sans flux de secours pendant l'arret.
    fn restart(&self, secours: bool) {
        self.engine.resume_after_restart(None, None, secours);
    }

    fn events_for(&self, id: i64) -> Vec<EntryEvent> {
        self.events().into_iter().filter(|e| e.entry.id == id).collect()
    }

    fn started_on_air(&self, id: i64) -> bool {
        self.has(Started, id) && self.current_id() == Some(id)
    }

    fn messages(&self) -> Vec<String> {
        self.incidents().into_iter().map(|i| i.message).collect()
    }

    #[track_caller]
    fn assert_told(&self, what: impl Fn(&str) -> bool) {
        assert!(self.messages().iter().any(|m| what(m)), "{:?}", self.messages());
    }

    fn get(&self, id: i64) -> PlaylistEntry {
        self.studio.get(id)
    }

    fn by_title(&self, title: &str) -> PlaylistEntry {
        let snapshot = self.studio.playlist.snapshot();
        snapshot.into_iter().find(|e| e.title == title).expect("ligne presente")
    }

    fn current_title(&self) -> String {
        self.engine.current().expect("une ligne a l'antenne").title()
    }

    #[track_caller]
    fn assert_position(&self, expected: TimeSpan, tolerance_ms: f64, why: &str) {
        assert_close!(
            self.current_position().total_milliseconds(),
            expected.total_milliseconds(),
            tolerance_ms,
            why
        );
    }

    #[track_caller]
    fn assert_passed(&self, id: i64) {
        let line = self.get(id);
        assert_eq!((line.status, line.note.as_deref()), (EntryStatus::Skipped, Some(PASSED)));
        assert!(self.events_for(id).is_empty(), "ni depart, ni as-run : le secours ne note rien");
    }

    fn wait_on_air(&self, id: i64, what: &str) {
        wait_until(|| self.started_on_air(id), 3.0, what);
    }

    fn wait_current(&self) {
        wait_until(|| self.current().is_some(), 3.0, "reprise");
    }
}

impl Deref for Proc {
    type Target = Observed;

    fn deref(&self) -> &Observed {
        &self.engine
    }
}

#[track_caller]
fn assert_match(pattern: &str, text: Option<&str>) {
    assert!(text.is_some_and(|t| is_match(pattern, t)), "{pattern} attendu : {text:?}");
}

fn is_match(pattern: &str, text: &str) -> bool {
    Regex::new(pattern).unwrap().is_match(text)
}

/// Ce que le magasin du serveur rend au redemarrage depuis l'etat persiste : precharge → en attente, le reste tel quel.
fn reload(persisted: &[PlaylistEntry]) -> Arc<Playlist> {
    let p = Playlist::new();
    p.mutate(|list| {
        list.extend(persisted.iter().cloned().map(|mut e| {
            if e.status == EntryStatus::Loaded {
                e.status = EntryStatus::Queued;
            }
            EntryRef::new(e)
        }));
    });
    let max = persisted.iter().map(|e| e.id).max().unwrap_or(0);
    while p.new_id() <= max {}
    Arc::new(p)
}

fn clock() -> Arc<ShiftedClock> {
    ShiftedClock::new(DateTime::utc_now())
}

fn playlist() -> Arc<Playlist> {
    Arc::new(Playlist::new())
}

fn hard(title: &str, seconds: f64, fixed: DateTime) -> PlaylistEntry {
    at(item(title, seconds), EntryTiming::Hard, fixed)
}

fn by_hand(entry: PlaylistEntry) -> PlaylistEntry {
    PlaylistEntry {
        origin: EntryOrigin::Manual,
        ..entry
    }
}

fn add(p: &Playlist, entry: PlaylistEntry) -> i64 {
    p.append(entry).id()
}

fn of(persisted: &[PlaylistEntry], id: i64) -> &PlaylistEntry {
    persisted.iter().find(|e| e.id == id).unwrap()
}

/// Premier demarrage (aucune ligne a reprendre) : la reprise habituelle lance la premiere ligne ; on la laisse jouer.
fn first_start(clock: &Arc<ShiftedClock>, p: &Arc<Playlist>, first: i64) -> Proc {
    let proc = Proc::new(clock, p.clone());
    proc.restart(false);
    proc.wait_on_air(first, "premiere ligne a l'antenne");
    sleep_ms(1000);
    proc
}

/// Joue la premiere ligne ~1 s puis arret propre : etat persiste, ancre de la ligne.
fn play_then_stop(clock: &Arc<ShiftedClock>, p: &Arc<Playlist>, first: i64) -> (Vec<PlaylistEntry>, DateTime) {
    let proc = first_start(clock, p, first);
    proc.stop();
    let persisted = p.snapshot();
    let anchor = of(&persisted, first).air_anchor_utc.unwrap();
    (persisted, anchor)
}

fn terminal(events: Vec<EntryEvent>) -> Vec<EntryEvent> {
    events.into_iter().filter(|e| matches!(e.kind, Ended | Cut | Interrupted)).collect()
}

#[test]
fn graceful_restart_mid_track_resumes_the_on_air_line_at_its_position() {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 30.0));
    let b = add(&p1, item("B", 30.0));

    let persisted = {
        let proc1 = first_start(&clock, &p1, a);
        proc1.stop(); // SIGTERM : position exacte notee, ligne pas marquee jouee
        assert!(
            terminal(proc1.events_for(a)).is_empty(),
            "rien n'est ecrit a l'arret pour la ligne a l'antenne"
        );
        p1.snapshot()
    };
    let at_stop = of(&persisted, a);
    assert_eq!(at_stop.status, EntryStatus::Playing, "l'arret propre ne marque pas la ligne jouee");
    let anchor = at_stop.air_anchor_utc.unwrap();
    let on_air = at_stop.air_stopped_at_utc.unwrap().since(anchor);
    assert_close!(on_air.total_milliseconds(), 1000.0, 300.0, "ancre = arret - position exacte");

    clock.jump(secs(6.0)); // service arrete 6 s (deploiement)
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(false);
    proc2.wait_on_air(a, "la ligne interrompue reprend");

    proc2.assert_position(clock.utc_now().since(anchor), 400.0, "cue-in + (maintenant - ancre)");
    assert!(proc2.current_position() > secs(6.5));
    let resumed = proc2.get(a);
    assert_eq!(
        resumed.started_at_utc, at_stop.started_at_utc,
        "le depart d'origine est garde (une seule ligne d'as-run)"
    );
    assert_eq!(resumed.air_stopped_at_utc, None);
    assert_match(
        r"^reprise après redémarrage à 0:0[78] \(arrêt de [67] s\)$",
        resumed.note.as_deref(),
    );
    assert!(
        proc2.get(b).is_pending(),
        "la suite n'est pas lancee : le titre en cours n'est plus saute"
    );
    assert!(proc2.events_for(b).is_empty());
    proc2.assert_told(|m| is_match(r"^Reprise après redémarrage : « A » à 0:0[78] \(arrêt de [67] s\)$", m));
    let starts = proc2.events_of(Started, a);
    assert_eq!(starts.len(), 1, "titre publie a nouveau (now-playing des encodeurs)");
}

#[test]
fn restart_near_the_end_of_the_line_goes_to_the_next_one_and_records_the_interruption() {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 5.0)); // segue a 4,85 s
    let b = add(&p1, item("B", 30.0));
    let (persisted, _) = play_then_stop(&clock, &p1, a);

    clock.jump(secs(2.5)); // a la reprise : ~3,5 s ecoulees, ~1,3 s avant le segue (< 3 s)
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(false);
    proc2.wait_on_air(b, "la suite part");

    assert!(proc2.current_position() < secs(1.0), "la suivante part a son debut, comme avant");
    let done = proc2.get(a);
    assert_eq!(done.status, EntryStatus::Played);
    assert_match("^interrompu \\(redémarrage\\) : fin trop proche", done.note.as_deref());
    let interrupted = proc2.single(Interrupted, a);
    assert_close!(
        interrupted.played.total_milliseconds(),
        1000.0,
        300.0,
        "diffuse jusqu'a l'arret propre"
    );
    assert_eq!(
        Some(interrupted.at_utc),
        of(&persisted, a).air_stopped_at_utc,
        "fin = instant de l'arret"
    );
    assert!(!proc2.has(Started, a), "jamais relancee");
    assert!(proc2.incident_with("reprise", "« A » non repris (fin trop proche").is_some());
}

#[test]
fn restart_across_a_hard_top_lets_the_hard_time_win() {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 60.0));
    let fixed = clock.utc_now().plus(secs(4.0));
    let top = add(&p1, hard("TOP", 10.0, fixed));
    add(&p1, item("C", 30.0));
    let (persisted, _) = play_then_stop(&clock, &p1, a);

    clock.jump(secs(6.0)); // le top de +4 s est tombe pendant l'arret (il y a ~3 s)
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(false);
    proc2.wait_on_air(top, "l'heure fixe due fait foi");

    let line = proc2.get(a);
    assert_eq!(line.status, EntryStatus::Played);
    assert_contains(line.note.as_deref(), "passée pendant l'arrêt");
    proc2.single(Interrupted, a);
    assert!(!proc2.has(Started, a));
    let why = "le top reprend a sa position (regle d'avant)";
    proc2.assert_position(clock.utc_now().since(fixed), 500.0, why);
}

#[test]
fn restart_just_before_a_hard_top_does_not_resume_the_line_and_the_top_leaves_on_time() {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 60.0));
    let fixed = clock.utc_now().plus(secs(5.0));
    let top = add(&p1, hard("TOP", 10.0, fixed));
    let (persisted, _) = play_then_stop(&clock, &p1, a);

    clock.jump(secs(2.2)); // a la reprise le top tombe dans ~1,5 s (< 3 s) : A ne reprend pas pour 1,5 s
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(false);
    wait_until(|| proc2.get(a).status == EntryStatus::Played, 3.0, "A terminee interrompue");
    assert_contains(proc2.get(a).note.as_deref(), "imminente");
    wait_until(|| proc2.started_on_air(top), 4.0, "le top part a son heure");
    let off = proc2.single(Started, top).at_utc.since(fixed);
    assert_close!(off.total_milliseconds(), 0.0, 150.0, "jamais avant son heure, a l'heure exacte");
    assert!(!proc2.has(Started, a));
}

#[test]
fn double_restart_within_seconds_resumes_the_same_line_not_the_next() {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 40.0));
    let b = add(&p1, item("B", 30.0));
    let c = add(&p1, item("C", 30.0));
    let (persisted1, anchor) = play_then_stop(&clock, &p1, a);
    clock.jump(secs(3.0));

    // Premier redemarrage : A reprend ; 15 s plus tard (ici 0,5 s de lecture puis un arret brutal), second redemarrage.
    let p2 = reload(&persisted1);
    let (persisted2, killed_at) = {
        let proc2 = Proc::new(&clock, p2.clone());
        proc2.restart(false);
        proc2.wait_on_air(a, "A reprend au premier redemarrage");
        sleep_ms(500);
        (p2.snapshot(), clock.utc_now()) // arret brutal : la base a ce que la derniere transition a ecrit
    };
    assert_eq!(of(&persisted2, a).status, EntryStatus::Playing);
    clock.jump(secs(4.0));

    let proc3 = Proc::new(&clock, reload(&persisted2));
    proc3.resume_after_restart(Some(killed_at), None, false);
    proc3.wait_on_air(a, "A reprend encore au second redemarrage");
    let why = "toujours au temps reel depuis le depart d'origine";
    proc3.assert_position(clock.utc_now().since(anchor), 600.0, why);
    assert_eq!(proc3.get(a).started_at_utc, of(&persisted1, a).started_at_utc);
    assert!(proc3.get(b).is_pending() && proc3.get(c).is_pending());
    assert!(
        proc3.events_for(b).is_empty(),
        "le suivant n'est pas lance (avant : B puis C sautes en 15 s)"
    );
    proc3.assert_told(|m| is_match(r"^Reprise après redémarrage : « A » à 0:\d\d \(arrêt de [45] s\)$", m));
}

#[test]
fn hard_kill_resumes_from_the_last_persisted_transition() {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 40.0));
    let b = add(&p1, item("B", 30.0));
    let (persisted, killed_at) = {
        let _proc1 = first_start(&clock, &p1, a);
        (p1.snapshot(), clock.utc_now()) // SIGKILL / coupure : pas d'arret propre, l'etat est celui de la transition « A part »
    };
    let at_kill = of(&persisted, a);
    let started = at_kill.started_at_utc.unwrap();
    assert_eq!(at_kill.status, EntryStatus::Playing);
    assert_eq!(at_kill.air_stopped_at_utc, None, "rien n'a pu etre note a l'arret");
    let off = at_kill.air_anchor_utc.unwrap().since(started);
    assert_close!(off.total_milliseconds(), 0.0, 1.0, "ancre ecrite au depart");
    clock.jump(secs(4.0));

    // Dernier signe de vie (bail du verrou, cote serveur) connu : l'arret est mesure.
    {
        let proc2 = Proc::new(&clock, reload(&persisted));
        proc2.resume_after_restart(Some(killed_at), None, false);
        proc2.wait_on_air(a, "A reprend apres l'arret brutal");
        proc2.assert_position(clock.utc_now().since(started), 400.0, "");
        proc2.assert_told(|m| is_match(r"^Reprise après redémarrage : « A » à 0:0[56] \(arrêt de [45] s\)$", m));
        assert!(proc2.events_for(b).is_empty());
    }

    // Ligne ecrite par un serveur d'avant (pas d'ancre) et aucun signe de vie connu : reprise au temps ecoule depuis le depart.
    let mut legacy = persisted.clone();
    legacy[0].air_anchor_utc = None;
    let proc3 = Proc::new(&clock, reload(&legacy));
    proc3.restart(false);
    proc3.wait_on_air(a, "A reprend sans ancre");
    proc3.assert_position(clock.utc_now().since(started), 400.0, "");
    proc3.assert_told(|m| m.ends_with("(durée d'arrêt inconnue)"));
}

#[test]
fn a_resumed_line_is_reported_once_with_the_downtime_taken_out_of_the_played_duration() {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 6.0)); // segue a 5,85 s, fin du fichier a 6 s
    let b = add(&p1, item("B", 30.0));
    let (persisted, before) = {
        let proc1 = first_start(&clock, &p1, a);
        proc1.stop();
        (p1.snapshot(), proc1.events_for(a))
    };
    clock.jump(secs(1.0));
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(false);
    proc2.wait_on_air(a, "A reprend");
    wait_until(|| proc2.get(a).status == EntryStatus::Played, 8.0, "A finit");
    wait_until(|| proc2.has(Started, b), 3.0, "B enchaine");
    wait_until(|| proc2.has(Ended, a), 1.0, "fin de A au journal");

    let ends = terminal([before, proc2.events_for(a)].concat());
    let [end] = &ends[..] else {
        panic!("une diffusion = une ligne d'as-run, meme coupee par un redemarrage : {ends:?}")
    };
    assert_eq!(end.kind, Ended);
    assert_eq!(
        end.entry.started_at_utc,
        of(&persisted, a).started_at_utc,
        "meme depart, donc meme cle d'as-run"
    );
    assert_match(r"^repris après redémarrage \(arrêt de [12] s\)$", end.note.as_deref());
    assert_close!(
        end.played.total_milliseconds(),
        5000.0,
        500.0,
        "~6 s de fichier moins la seconde perdue pendant l'arret"
    );
}

#[test]
fn a_line_being_faded_when_the_engine_stops_is_finished_and_never_comes_back() {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 30.0));
    let b = add(&p1, item("B", 30.0));
    let persisted = {
        let proc1 = first_start(&clock, &p1, a);
        proc1.set_mode(PlayoutMode::Assist);
        proc1.fade_entry(a, Some(secs(3.0)));
        wait_until(|| proc1.snapshot().current.is_some(), 1.0, "toujours en fondu");
        sleep_ms(200);
        proc1.stop();
        proc1.single(Cut, a); // l'arret termine la ligne coupee (as-run)
        p1.snapshot()
    };
    assert_eq!(of(&persisted, a).status, EntryStatus::Played);
    clock.jump(secs(2.0));
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(false);
    proc2.wait_on_air(b, "la suite part");
    assert!(proc2.events_for(a).is_empty(), "l'operateur l'avait coupee : elle ne revient pas");
}

#[test]
fn a_start_never_confirmed_by_the_audio_thread_goes_back_to_the_queue() {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 30.0));
    // Etat persiste a l'instant du kill : depart demande (Playing) mais jamais confirme (pas de depart note).
    let mut persisted = p1.snapshot();
    persisted[0].status = EntryStatus::Playing;
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(false);
    proc2.wait_on_air(a, "A part normalement");
    assert!(proc2.current_position() < secs(1.0), "rien n'etait sorti : elle part a son debut");
    assert!(!proc2.has(Interrupted, a));
}

#[test]
fn server_taking_the_air_back_from_a_studio_keeps_what_its_warm_standby_is_playing() {
    // Rendu d'antenne (ADR-0008) : la veille chaude du serveur a suivi la playlist et joue deja la bonne ligne a la bonne position. Avant, la reprise lancait en plus la ligne suivante
    // par-dessus (deux titres en meme temps).
    let clock = clock();
    let p = playlist();
    let a = add(&p, item("A", 30.0));
    let b = add(&p, item("B", 30.0));
    let proc = Proc::new(&clock, p);
    proc.resume_at_current_time(Some(ms(100)), false);
    proc.wait_on_air(a, "A a l'antenne");
    sleep_ms(500);
    let before = proc.current_position();

    proc.resume_at_current_time(Some(secs(1.0)), true);
    let told = || proc.messages().iter().any(|m| m.contains("déjà à l'antenne"));
    wait_until(told, 2.0, "incident de reprise");
    sleep_ms(300);
    assert_eq!(proc.current_id(), Some(a));
    assert!(proc.current_position() > before, "A continue sans repartir");
    let slots = proc.snapshot().slot_entries.unwrap();
    assert_eq!(slots.iter().filter(|id| **id == Some(a)).count(), 1);
    assert_ne!(proc.get(b).status, EntryStatus::Playing, "rien ne part par-dessus");
    assert!(proc.events_for(b).is_empty());
}

// ------------------------------------------------------------------ suite continuee par le flux de secours (complement ADR-0051 du 2026-11-08)

#[test]
fn with_the_secours_a_line_finished_during_the_stop_hands_over_where_the_schedule_is_not_to_the_start_of_the_next_line() {
    // Deploiement du 08/11 a 21:30 : « Your Loving » finit pendant l'arret, le secours enchaine le sweeper puis le titre suivant ; le serveur de retour relancait le sweeper a son debut, et
    // la PROD reentendait ce que le secours venait de diffuser.
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 5.0)); // segue a 4,85 s
    let b = add(&p1, item("SWEEPER", 3.0)); // 2,85 s d'antenne
    let c = add(&p1, item("C", 8.0));
    let d = add(&p1, item("D", 30.0));
    let (persisted, anchor) = play_then_stop(&clock, &p1, a);

    clock.jump(secs(9.0)); // a la reprise : A finie depuis ~5 s, le sweeper aussi, C depuis ~2,3 s
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(true);
    proc2.wait_current();

    assert_eq!(
        proc2.current_title(),
        "C",
        "le secours a joue le sweeper et le debut de C : le serveur ne les rejoue pas"
    );
    let expected = clock.utc_now().since(anchor) - secs(4.85 + 2.85);
    proc2.assert_position(expected, 400.0, "la ou en est la suite depuis la fin de A");
    proc2.assert_passed(b);
    assert!(proc2.get(d).is_pending());
    proc2.single(Interrupted, a); // A diffusee jusqu'a l'arret : une ligne d'as-run, comme avant
    proc2.assert_told(|m| m.starts_with("Redémarrage : « A » non repris (fini pendant l'arrêt) ; la suite reprend là où elle en est"));
    proc2.assert_told(|m| m.starts_with("Reprise d'antenne sur « C » à +00:0") && m.contains("passé pendant l'arrêt : « SWEEPER »"));

    // As-run de C : une ligne, la part diffusee par ce serveur seulement (le debut est passe pendant l'arret, comme le trou d'une ligne reprise).
    wait_until(|| !terminal(proc2.events_for(c)).is_empty(), 10.0, "C finit");
    assert_eq!(proc2.get(c).status, EntryStatus::Played);
    let ends = terminal(proc2.events_for(c));
    assert_eq!(ends.len(), 1);
    assert_match(
        r"^repris à 0:0[23] après redémarrage \(début pendant l'arrêt\)$",
        ends[0].note.as_deref(),
    );
    assert_close!(
        ends[0].played.total_milliseconds(),
        7850.0 - expected.total_milliseconds(),
        500.0,
        "sans le debut joue pendant l'arret"
    );
}

#[test]
fn without_the_secours_a_line_finished_during_the_stop_still_hands_over_to_the_next_line_from_its_start() {
    // Pas de secours (ou une station qu'il ne couvre pas) : les auditeurs n'ont rien entendu pendant l'arret, la regle d'avant reste (la suite part a son debut).
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 5.0));
    let b = add(&p1, item("SWEEPER", 3.0));
    add(&p1, item("C", 8.0));
    let (persisted, _) = play_then_stop(&clock, &p1, a);

    clock.jump(secs(9.0));
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(false);
    proc2.wait_on_air(b, "la suite part");
    assert!(proc2.current_position() < secs(1.0), "a son debut, comme avant");
    proc2.assert_told(|m| m == "Redémarrage : « A » non repris (fini pendant l'arrêt) ; l'antenne reprend à l'heure courante");
}

#[test]
fn with_the_secours_a_long_stop_passes_every_line_played_meanwhile() {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 5.0));
    let ad = PlaylistEntry {
        kind: ItemKind::Ad,
        ..item("C", 4.0)
    };
    let passed = [add(&p1, item("B", 3.0)), add(&p1, ad), add(&p1, item("D", 3.0))];
    let e = add(&p1, item("E", 30.0));
    let (persisted, anchor) = play_then_stop(&clock, &p1, a);

    clock.jump(secs(16.0)); // B, C (une pub) et D ont ete joues par le secours, E depuis ~2,6 s
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(true);
    proc2.wait_on_air(e, "E reprend");

    let expected = clock.utc_now().since(anchor) - secs(4.85 + 2.85 + 3.85 + 2.85);
    proc2.assert_position(expected, 400.0, "");
    for id in passed {
        proc2.assert_passed(id);
    }
    proc2.assert_told(|m| m.starts_with("Reprise d'antenne sur « E »") && m.contains("passés pendant l'arrêt : « B », « C », « D »"));
    // Trace durable par ligne (une pub passee sur le secours n'a pas d'as-run : l'incident, ecrit en base par le serveur, la garde avec son type).
    let told = |i: &AutomationIncident| i.message.starts_with("Passé pendant l'arrêt (flux de secours)");
    let per_line: Vec<_> = proc2.incidents().into_iter().filter(told).collect();
    assert_eq!(per_line.iter().map(|i| i.entry_id).collect::<Vec<_>>(), passed.map(Some));
    let ad = r"^Passé pendant l'arrêt \(flux de secours\) : publicité « test – C », prévu à \d\d:\d\d(:\d\d)?$";
    assert_match(ad, Some(&per_line[1].message));
}

#[test]
fn with_the_secours_a_line_with_less_than_three_seconds_left_is_passed_and_the_next_one_starts_at_its_beginning() {
    // Meme regle que pour la ligne interrompue : jamais une fin de 1 s relancee en fondu ; la suivante part, en avance d'autant.
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 5.0));
    let b = add(&p1, item("B", 6.0)); // 5,85 s d'antenne : de 4,85 a 10,7 s
    let c = add(&p1, item("C", 30.0));
    let (persisted, _) = play_then_stop(&clock, &p1, a);

    clock.jump(secs(8.0)); // a la reprise (~9,1 s) il reste ~1,6 s a B
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(true);
    proc2.wait_on_air(c, "C part");
    assert!(proc2.current_position() < secs(1.0));
    proc2.assert_passed(b);
}

#[test]
fn with_the_secours_the_usual_restart_mid_track_is_unchanged() {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 30.0));
    let b = add(&p1, item("B", 30.0));
    let (persisted, anchor) = play_then_stop(&clock, &p1, a);

    clock.jump(secs(6.0));
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(true);
    proc2.wait_on_air(a, "A reprend");
    let why = "cue-in + (maintenant - ancre), comme sans secours";
    proc2.assert_position(clock.utc_now().since(anchor), 400.0, why);
    let note = proc2.get(a).note;
    assert_match(r"^reprise après redémarrage à 0:0[78] \(arrêt de [67] s\)$", note.as_deref());
    assert!(proc2.get(b).is_pending());
    assert!(proc2.events_for(b).is_empty());
}

fn a_hard_time_fallen_during_the_stop(secours: bool) {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 60.0));
    let fixed = clock.utc_now().plus(secs(4.0));
    let top = add(&p1, hard("TOP", 3.0, fixed));
    let c = add(&p1, item("C", 30.0));
    let (persisted, _) = play_then_stop(&clock, &p1, a);

    clock.jump(secs(9.0)); // TOP de +4 a +6,85 s ; C depuis ~3 s
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(secours);
    proc2.wait_on_air(c, "C reprend");
    proc2.assert_position(clock.utc_now().since(fixed) - secs(2.85), 400.0, "");
    let note = proc2.get(a).note;
    assert_contains(note.as_deref(), "heure fixe");
    assert_contains(note.as_deref(), "passée pendant l'arrêt");
    assert!(proc2.events_for(top).is_empty(), "le top n'est pas rejoue");
    let expected = if secours { PASSED } else { "dépassé à la reprise" };
    assert_eq!(proc2.get(top).note.as_deref(), Some(expected));
}

/// Deja vrai avant le correctif (une heure fixe due fait foi, la suite est projetee depuis elle) : le serveur rejoint le secours, qui l'a tiree a son heure.
#[test]
fn a_hard_time_fallen_during_the_stop_still_decides_and_the_schedule_runs_from_it() {
    std::thread::scope(|s| {
        s.spawn(|| a_hard_time_fallen_during_the_stop(false));
        a_hard_time_fallen_during_the_stop(true);
    });
}

fn a_line_played_before_a_fallen_hard_time(secours: bool) {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 5.0)); // 0 a 4,85 s
    let b = add(&p1, by_hand(item("B", 3.0))); // 4,85 a 7,7 s
    let fixed = clock.utc_now().plus(secs(9.0));
    let top = add(&p1, hard("TOP", 3.0, fixed)); // ~9 a ~11,85 s
    let c = add(&p1, item("C", 30.0));
    let (persisted, _) = play_then_stop(&clock, &p1, a);

    clock.jump(secs(12.0)); // a la reprise (~13 s) : C depuis ~1 s sur le secours
    let proc2 = Proc::new(&clock, reload(&persisted));
    proc2.restart(secours);
    proc2.wait_current();

    assert!(proc2.events_for(top).is_empty(), "le top n'est jamais rejoue");
    if !secours {
        assert_eq!(
            proc2.current_id(),
            Some(b),
            "regle d'avant : l'insertion a la main passe juste apres le top"
        );
        return;
    }
    assert_eq!(proc2.current_id(), Some(c), "B est passe avant le top, sur le secours");
    proc2.assert_position(clock.utc_now().since(fixed) - secs(2.85), 400.0, "");
    proc2.assert_passed(b);
    let told = |m: &str| m.starts_with("Reprise d'antenne sur « C »") && m.contains("passés pendant l'arrêt : « B », « TOP »");
    wait_until(|| proc2.messages().iter().any(|m| told(m)), 1.0, "incident de reprise");
    assert!(
        !proc2.messages().iter().any(|m| m.starts_with("Heure fixe")),
        "rien n'a ete saute par le top : tout etait passe"
    );
}

/// A, puis B (insere a la main), un trou, le TOP a +9 s, puis C. Le secours joue la fin de A, B, se tait jusqu'au TOP, le tire, puis C. Sans secours, la regle des restes garde B pour apres
/// le TOP (personne ne l'a entendu) ; avec lui, B est deja passe : le rejouer serait un doublon.
#[test]
fn a_line_inserted_by_hand_and_played_before_a_hard_time_fallen_during_the_stop_is_not_played_again_after_it() {
    std::thread::scope(|s| {
        s.spawn(|| a_line_played_before_a_fallen_hard_time(false));
        a_line_played_before_a_fallen_hard_time(true);
    });
}

#[test]
fn an_old_secours_that_started_the_next_line_early_is_rejoined_with_at_most_that_advance_and_never_from_the_start() {
    // Secours f0e3f83 (en production le 08/11) : a la perte, « fin trop proche » (moins de 3 s) le fait passer tout de suite a la suite, en avance sur la fin de la ligne. Un serveur
    // corrige, face a lui, reentend au plus cette avance (ici 1,5 s), plus jamais le sweeper ni le debut du titre.
    let clock = clock();
    let now = clock.utc_now();
    let anchor = now.plus(secs(-58.35)); // segue a 59,85 s : il reste 1,5 s
    let persisted = stopped_during(item("A", 60.0), anchor, now, [item("SWEEPER", 3.0), item("C", 60.0)]);
    let (b, c) = (persisted[1].id, persisted[2].id);
    let segue = anchor.plus(secs(59.85));

    let old_secours = Proc::new(&clock, reload(&persisted)); // regle d'avant : 3 s, pas de suite continuee
    old_secours.resume_after_restart(None, Some(ms(300)), false);
    old_secours.wait_on_air(b, "l'ancien secours passe au sweeper");
    let taken_over = old_secours.single(Started, b).at_utc;
    wait_until(|| old_secours.started_on_air(c), 6.0, "puis a C");
    sleep_ms(1500);

    let server = Proc::new(&clock, reload(&persisted));
    server.restart(true);
    server.wait_current();
    assert_eq!(server.current_title(), "C", "jamais le sweeper a nouveau");
    sleep_ms(200);
    let behind = old_secours.current_position() - server.current_position();
    assert_close!(
        behind.total_milliseconds(),
        segue.since(taken_over).total_milliseconds(),
        500.0,
        "l'avance prise par l'ancien secours, et rien d'autre"
    );
}

// ------------------------------------------------------------------ relecture du 2026-11-08 (commandes, lignes sautees en 0 s, insertion coupee par un top, second redemarrage)

/// Etat persiste a la main : `a` a l'antenne depuis `anchor`, arret propre a `stop`, puis les lignes donnees.
fn stopped_during(a: PlaylistEntry, anchor: DateTime, stop: DateTime, next: impl IntoIterator<Item = PlaylistEntry>) -> Vec<PlaylistEntry> {
    let p = Playlist::new();
    p.append(PlaylistEntry {
        status: EntryStatus::Playing,
        started_at_utc: Some(anchor),
        air_anchor_utc: Some(anchor),
        air_stopped_at_utc: Some(stop),
        ..a
    });
    p.append_range(next);
    p.snapshot()
}

fn hard_command(title: &str, fixed: DateTime) -> PlaylistEntry {
    let command = PlaylistEntry::command_entry(&format!("Log message={title}"), Some(title));
    at(command, EntryTiming::Hard, fixed)
}

type Ran = Arc<Mutex<Vec<(String, DateTime)>>>;

fn record_commands(proc: &Proc, clock: &Arc<ShiftedClock>) -> Ran {
    let ran = Ran::default();
    let (into, clock) = (ran.clone(), clock.clone());
    proc.set_command_runner(Some(Arc::new(move |text: &str| {
        into.lock().unwrap().push((text.to_owned(), clock.utc_now()));
        Ok(())
    })));
    ran
}

/// Vrais fichiers pour les tests ou l'automation verifie leur presence : chacun contient la description synthetique du signal.
struct FileSpecDecoderFactory(SyntheticDecoderFactory);

impl AudioDecoderFactory for FileSpecDecoderFactory {
    fn supports(&self, _path: &str) -> bool {
        true
    }

    fn open(&self, path: &str, target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        self.0.open(&std::fs::read_to_string(path)?, target)
    }
}

#[test]
fn with_the_secours_a_command_is_never_the_line_to_resume_and_a_hard_one_still_runs_at_its_time() {
    // Relecture : une commande a heure fixe apres les lignes passees devenait la ligne a reprendre (« attend son heure »), puis partait tout de suite et le titre suivant repartait de son
    // debut.
    let clock = clock();
    let now = clock.utc_now();
    let anchor = now.plus(secs(-10.0));
    let later_at = now.plus(secs(3.0));
    let next = [
        item("B", 3.0),
        hard_command("tombee", anchor.plus(secs(6.0))), // son heure est passee pendant l'arret
        hard_command("plus-tard", later_at),
        item("C", 60.0),
    ];
    let persisted = stopped_during(item("A", 5.0), anchor, anchor.plus(secs(1.0)), next);

    let server = Proc::new(&clock, reload(&persisted));
    let ran = record_commands(&server, &clock);
    server.restart(true);
    server.wait_current();

    assert_eq!(
        server.current_title(),
        "C",
        "B est passe pendant l'arret, une commande ne se reprend pas"
    );
    server.assert_position(clock.utc_now().since(anchor) - secs(4.85 + 2.85), 400.0, "");
    assert!(
        ran.lock().unwrap().is_empty(),
        "la commande a heure fixe attend son heure, celle tombee pendant l'arret n'est pas rejouee"
    );
    assert_eq!(
        server.by_title("tombee").note.as_deref(),
        Some("passé pendant l'arrêt (flux de secours) : commande non exécutée")
    );

    wait_until(|| !ran.lock().unwrap().is_empty(), 5.0, "la commande part a son heure");
    let ran = ran.lock().unwrap().clone();
    assert_eq!(ran.len(), 1);
    assert_contains(Some(&ran[0].0), "plus-tard");
    assert_close!(ran[0].1.since(later_at).total_milliseconds(), 0.0, 150.0, "");
    assert_eq!(server.current_title(), "C", "l'antenne ne bouge pas");
    server.single(Started, server.by_title("C").id); // C n'est jamais relance de son debut
}

#[test]
fn with_the_secours_a_command_after_a_passed_tail_runs_when_the_next_line_starts() {
    // Relecture : B passee par la regle des 3 s, suivie d'une commande : la commande etait chargee comme un fichier (« Fichier illisible »), jamais executee.
    let clock = clock();
    let anchor = clock.utc_now().plus(secs(-9.1)); // B de 4,85 a 10,7 s : il lui reste ~1,6 s
    let command = PlaylistEntry::command_entry("Log message=ecran", Some("CMD"));
    let next = [item("B", 6.0), command, item("C", 60.0)];
    let persisted = stopped_during(item("A", 5.0), anchor, anchor.plus(secs(1.0)), next);

    let server = Proc::new(&clock, reload(&persisted));
    let ran = record_commands(&server, &clock);
    server.restart(true);
    server.wait_on_air(server.by_title("C").id, "C part");
    wait_until(|| !ran.lock().unwrap().is_empty(), 2.0, "la commande part au depart de C");
    assert!(server.current_position() < secs(1.0));
    assert_eq!(ran.lock().unwrap().len(), 1);
    wait_until(|| server.by_title("CMD").status == EntryStatus::Played, 1.0, "commande executee");
    assert!(!server.messages().iter().any(|m| m.contains("illisible")));
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("radio-reprise-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn line(&self, title: &str, seconds: f64) -> PlaylistEntry {
        let e = item(title, seconds);
        let path = self.0.join(format!("{title}.const"));
        std::fs::write(&path, &e.file_path).unwrap();
        from_path(e, &path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn from_path(entry: PlaylistEntry, path: &Path) -> PlaylistEntry {
    PlaylistEntry {
        file_path: path.to_string_lossy().into_owned(),
        ..entry
    }
}

#[test]
fn with_the_secours_a_missing_file_or_a_hook_takes_no_time_in_the_projection() {
    // Relecture : le secours saute en 0 s un fichier absent et des extraits a venir (il ne les rend jamais) ; la projection leur donnait leur duree, le serveur revenait en retard d'autant,
    // ou sur eux (ouverture en echec, et le titre suivant repartait de son debut). Au-dela des trois lignes prechargees (celles-la, le prechargement les saute deja).
    let dir = TempDir::new();
    let clock = clock();
    let anchor = clock.utc_now().plus(secs(-12.0));
    let hook = PlaylistEntry {
        kind: ItemKind::Hook,
        file_path: format!("{}3", PlaylistEntry::HOOK_SCHEME),
        ..item("EXTRAITS", 8.0)
    };
    let next = [
        dir.line("S1", 1.5),
        dir.line("S2", 1.5),
        dir.line("S3", 1.5),
        from_path(item("ABSENT", 4.0), &dir.0.join("absent.const")),
        hook,
        dir.line("C", 30.0),
    ];
    let persisted = stopped_during(dir.line("A", 5.0), anchor, anchor.plus(secs(1.0)), next);

    let decoders = Arc::new(FileSpecDecoderFactory(SyntheticDecoderFactory::new()));
    let server = Proc::with(&clock, reload(&persisted), true, decoders);
    server.restart(true);
    server.wait_current();

    assert_eq!(server.current_title(), "C");
    let expected = clock.utc_now().since(anchor) - secs(4.85 + 3.0 * 1.35);
    server.assert_position(expected, 400.0, "fichier absent et extraits : 0 s, comme sur le secours");
    let note = |title| server.by_title(title).note.unwrap();
    assert_eq!(note("ABSENT"), format!("{PASSED} : pas diffusé, fichier manquant"));
    assert_eq!(note("EXTRAITS"), format!("{PASSED} : pas diffusé, extraits à venir non rendus"));
    let told = |m: &String| m.starts_with("Reprise d'antenne sur « C »") && m.contains("« S1 », « S2 », « S3 »") && !m.contains("ABSENT");
    wait_until(|| server.messages().iter().any(told), 1.0, "incident de reprise");
}

fn a_line_started_before_a_fallen_hard_time(secours: bool) {
    let clock = clock();
    let anchor = clock.utc_now().plus(secs(-14.0));
    let fixed = anchor.plus(secs(8.5));
    let next = [
        by_hand(item("B", 6.0)), // 4,85 a 10,7 s, coupee a 8,5 s
        hard("TOP", 3.0, fixed), // 8,5 a 11,35 s
        item("C", 30.0),         // depuis 11,35 s : ~2,65 s a la reprise
    ];
    let persisted = stopped_during(item("A", 5.0), anchor, anchor.plus(secs(1.0)), next);

    let server = Proc::new(&clock, reload(&persisted));
    server.restart(secours);
    server.wait_current();
    if secours {
        assert_eq!(
            server.current_title(),
            "C",
            "B est partie avant le top : passee, pas gardee pour apres lui"
        );
        server.assert_position(clock.utc_now().since(fixed) - secs(2.85), 400.0, "");
        assert_eq!(server.by_title("B").note.as_deref(), Some(PASSED));
    } else {
        assert_eq!(
            server.current_title(),
            "B",
            "regle d'avant : personne ne l'a entendue, elle passe apres le top"
        );
    }
}

/// Relecture : B (insertion a la main) part avant le TOP et est coupee par lui sur le secours ; elle etait gardee pour apres le TOP et rejouee.
#[test]
fn a_line_inserted_by_hand_that_started_before_a_hard_time_fallen_during_the_stop_is_not_played_again() {
    a_line_started_before_a_fallen_hard_time(false);
    a_line_started_before_a_fallen_hard_time(true);
}

#[test]
fn a_second_restart_during_a_joined_line_does_not_count_what_the_secours_played_in_the_as_run() {
    let clock = clock();
    let p1 = playlist();
    let a = add(&p1, item("A", 5.0));
    add(&p1, item("SWEEPER", 3.0));
    let c = add(&p1, item("C", 12.0)); // 11,85 s d'antenne
    let (persisted1, anchor) = play_then_stop(&clock, &p1, a);

    // Premier retour : C rejointe a ~2,3 s (debut joue par le secours) ; 1 s plus tard, nouvel arret propre.
    clock.jump(secs(9.0));
    let p2 = reload(&persisted1);
    let (persisted2, joined_at) = {
        let proc2 = Proc::new(&clock, p2.clone());
        proc2.restart(true);
        proc2.wait_on_air(c, "C rejointe");
        let joined_at = clock.utc_now().since(anchor) - secs(4.85 + 2.85);
        sleep_ms(1000);
        proc2.stop();
        (p2.snapshot(), joined_at)
    };

    // Second retour 2 s plus tard : C reprend (meme titre) et va a sa fin.
    clock.jump(secs(2.0));
    let proc3 = Proc::new(&clock, reload(&persisted2));
    proc3.restart(true);
    proc3.wait_on_air(c, "C reprend");
    wait_until(|| !terminal(proc3.events_for(c)).is_empty(), 12.0, "C finit");
    let ends = terminal(proc3.events_for(c));
    assert_eq!(ends.len(), 1);
    assert_close!(
        ends[0].played.total_milliseconds(),
        11_850.0 - joined_at.total_milliseconds() - 2000.0,
        600.0,
        "ni le debut joue par le secours au premier arret, ni le second arret"
    );
}
