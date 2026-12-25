//! Moteur d'automation sur horloge logicielle (10 ms) et decodeur synthetique. Temps reel, elements courts.

use std::sync::{Arc, Mutex};

use radio_audio::rendering::{HookRender, HookRenderer, HookSource};
use radio_audio::{CancellationToken, TimeSpan};
use radio_automation::*;
use radio_contracts::{CuePointsDto, DateTime, ItemKind};

use crate::common::{FMT, Observed, Studio, assert_contains, at, item, ms, null_output, options, secs, sleep_ms, wait_until};

fn fast(check_files_exist: bool) -> AutomationOptions {
    AutomationOptions {
        hard_fade: ms(100),
        check_files_exist,
        ..options(3)
    }
}

fn engine(studio: &Studio, mode: PlayoutMode) -> Observed {
    studio.engine(mode, fast(false))
}

fn with_path(seconds: f64, path: impl Into<String>) -> PlaylistEntry {
    PlaylistEntry {
        file_path: path.into(),
        ..item(&format!("item {seconds}s"), seconds)
    }
}

fn hard(seconds: f64, fixed: DateTime) -> PlaylistEntry {
    at(item(&format!("item {seconds}s"), seconds), EntryTiming::Hard, fixed)
}

fn played(studio: &Studio, id: i64) -> bool {
    studio.status(id) == EntryStatus::Played
}

// ------------------------------------------------------------------ « extraits à venir » (ADR-0029)

#[derive(Default)]
struct FakeHookRenderer {
    calls: Mutex<Vec<Vec<HookSource>>>,
}

impl HookRenderer for FakeHookRenderer {
    fn render(&self, sources: &[HookSource], crossfade: TimeSpan, _cancel: &CancellationToken) -> Option<HookRender> {
        self.calls.lock().unwrap().push(sources.to_vec());
        let hooks: TimeSpan = sources.iter().map(|s| s.hook_out - s.hook_in).sum();
        let total = hooks - crossfade * (sources.len() as i64 - 1).max(0);
        let frames = (f64::from(FMT.sample_rate) * total.total_seconds()) as i64;
        Some(HookRender {
            file_path: format!("const:0.4:{frames}"),
            duration: total,
        })
    }
}

fn engine_with_hooks(studio: &Studio, renderer: &Arc<FakeHookRenderer>) -> Observed {
    let options = AutomationOptions {
        hook_renderer: Some(renderer.clone()),
        hook_crossfade_ms: 50,
        ..fast(false)
    };
    studio.engine(PlayoutMode::Auto, options)
}

fn placeholder(count: i32) -> PlaylistEntry {
    PlaylistEntry::hook_placeholder(count, PlaylistEntry::HOOK_NOMINAL_MS, None)
}

fn add_with_hook(studio: &Studio, from: i32, to: i32) -> i64 {
    let e = studio.add(0.6);
    let cues = CuePointsDto {
        hook_in_ms: Some(from),
        hook_out_ms: Some(to),
        ..e.cues()
    };
    assert!(studio.playlist.update_cues(e.id(), &cues, None));
    e.id()
}

#[test]
fn hook_placeholder_is_rendered_from_the_next_titles_hooks_before_it_plays() {
    let studio = Studio::new();
    let renderer = Arc::new(FakeHookRenderer::default());
    let hook = studio.playlist.append(placeholder(2)).id();
    add_with_hook(&studio, 100, 400); // 300 ms
    add_with_hook(&studio, 0, 350); // 350 ms
    add_with_hook(&studio, 100, 500); // troisieme : pas demande
    let engine = engine_with_hooks(&studio, &renderer);
    engine.start().unwrap();
    let ready = || studio.get(hook).file_path.starts_with("const:");
    wait_until(ready, 3.0, "le montage doit etre rendu au prechargement");
    let rendered = studio.get(hook);
    assert_eq!(rendered.duration_ms, 600, "300 + 350 - 50 ms de fondu enchaine");
    assert_eq!(rendered.kind, ItemKind::Hook);
    let note = rendered.note.unwrap();
    assert!(note.starts_with("extraits : item 0") && note.contains(" · item 0"), "{note}");
    {
        let calls = renderer.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].len(), 2, "deux titres demandes, le troisieme n'est pas pris");
        assert_eq!((calls[0][0].hook_in, calls[0][1].hook_out), (ms(100), ms(350)));
    }

    engine.play_next();
    wait_until(|| played(&studio, hook), 5.0, "le montage doit passer a l'antenne");
    assert!(engine.has(EntryEventKind::Started, hook));
    assert!(engine.incident_with("hook", "").is_none());
}

#[test]
fn hook_placeholder_is_skipped_with_an_incident_when_it_cannot_be_rendered() {
    let studio = Studio::new();
    let hook = studio.playlist.append(placeholder(3)).id();
    studio.add(0.5);
    let engine = engine(&studio, PlayoutMode::Auto); // aucun moteur de rendu
    engine.start().unwrap();
    let incident = || engine.incident_with("hook", "rendu").is_some();
    wait_until(incident, 3.0, "sans moteur de rendu, l'element est saute avec un incident");
    assert_eq!(studio.status(hook), EntryStatus::Skipped);
}

#[test]
fn hook_placeholder_is_skipped_when_no_following_title_has_a_hook() {
    let studio = Studio::new();
    let renderer = Arc::new(FakeHookRenderer::default());
    let hook = studio.playlist.append(placeholder(3)).id();
    studio.add(0.5);
    studio.add(0.5);
    let engine = engine_with_hooks(&studio, &renderer);
    engine.start().unwrap();
    let incident = || engine.incident_with("hook", "aucun titre").is_some();
    wait_until(incident, 3.0, "aucun hook a monter : saute avec un incident");
    assert_eq!(studio.status(hook), EntryStatus::Skipped);
    assert!(renderer.calls.lock().unwrap().is_empty());
}

/// Absent du C# : la reprise y chargeait « hook:2 » comme un fichier, et l'element etait saute comme illisible.
#[test]
fn a_resume_renders_the_hook_placeholder_it_starts_on() {
    let studio = Studio::new();
    let renderer = Arc::new(FakeHookRenderer::default());
    let hook = studio.playlist.append(placeholder(2)).id();
    add_with_hook(&studio, 100, 400);
    add_with_hook(&studio, 0, 350);
    let engine = engine_with_hooks(&studio, &renderer);
    engine.resume_at_current_time(Some(TimeSpan::ZERO), false); // avant tout prechargement
    engine.start().unwrap();
    wait_until(|| engine.current_id() == Some(hook), 3.0, "le montage passe a l'antenne");
    assert_eq!(studio.get(hook).duration_ms, 600);
    assert_eq!(engine.incidents().iter().map(|i| i.kind.as_str()).collect::<Vec<_>>(), ["reprise"]);
}

#[test]
fn a_resume_skips_a_hook_placeholder_it_cannot_render() {
    let studio = Studio::new();
    let hook = studio.playlist.append(placeholder(2)).id();
    let next = studio.add(0.5).id();
    let engine = engine(&studio, PlayoutMode::Auto); // aucun moteur de rendu
    engine.resume_at_current_time(Some(TimeSpan::ZERO), false);
    engine.start().unwrap();
    wait_until(|| engine.current_id() == Some(next), 3.0, "la suite part sans les extraits");
    assert_eq!(studio.status(hook), EntryStatus::Skipped);
    let kinds: Vec<_> = engine.incidents().into_iter().map(|i| i.kind).collect();
    assert_eq!(kinds, ["hook", "reprise"], "un seul incident pour les extraits");
}

// ------------------------------------------------------------------ « Commande » (ADR-0030)

fn recorder(engine: &AutomationEngine) -> Arc<Mutex<Vec<String>>> {
    let ran = Arc::new(Mutex::new(Vec::new()));
    let into = ran.clone();
    engine.set_command_runner(Some(Arc::new(move |text: &str| {
        into.lock().unwrap().push(text.to_owned());
        Ok(())
    })));
    ran
}

#[test]
fn command_entries_run_when_reached_and_never_take_air_time() {
    let studio = Studio::new();
    let a = studio.add(0.5).id();
    let command = PlaylistEntry::command_entry("Log level=Info message=top; PlayNext", Some("Top"));
    let cmd = studio.playlist.append(command).id();
    let b = studio.add(0.5).id();
    let engine = engine(&studio, PlayoutMode::Auto);
    let ran = recorder(&engine);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| played(&studio, b), 6.0, "b doit passer apres la commande");
    let c = studio.get(cmd);
    assert_eq!((c.status, c.air_length()), (EntryStatus::Played, TimeSpan::ZERO));
    assert_eq!(c.note.as_deref(), Some("commande exécutée"));
    assert_eq!(*ran.lock().unwrap(), ["Log level=Info message=top; PlayNext"]);
    let events = engine.events();
    let started = |id| {
        events
            .iter()
            .position(|e| e.entry.id == id && e.kind == EntryEventKind::Started)
            .unwrap()
    };
    assert!(
        started(cmd) > started(a),
        "la commande n'est pas executee tant que a n'a pas pris l'antenne"
    );
    assert!(
        started(cmd) < started(b),
        "elle s'execute quand b prend l'antenne (ou a la fin de a)"
    );
    let kinds: Vec<_> = events.iter().filter(|e| e.entry.id == cmd).map(|e| e.kind).collect();
    assert_eq!(kinds, [EntryEventKind::Started, EntryEventKind::Ended]);
    assert!(engine.incident_with("commande", "").is_none());
}

#[test]
fn leading_commands_run_before_play_next_and_are_skipped_without_a_runner() {
    let studio = Studio::new();
    let command = PlaylistEntry::command_entry("SetMode mode=Auto", Some("Mode"));
    let cmd = studio.playlist.append(command).id();
    let a = studio.add(0.5).id();
    let engine = engine(&studio, PlayoutMode::Auto);
    let ran = recorder(&engine);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| played(&studio, a), 5.0, "a doit passer");
    assert_eq!(*ran.lock().unwrap(), ["SetMode mode=Auto"]);
    assert_eq!(studio.status(cmd), EntryStatus::Played);

    // Sans executeur : sautee avec un incident, l'element suivant part quand meme
    engine.set_command_runner(None);
    let cmd = studio.playlist.append(PlaylistEntry::command_entry("PlayNext", None)).id();
    let b = studio.add(0.5).id();
    wait_until(|| played(&studio, b), 6.0, "b doit passer malgre la commande sautee");
    assert_eq!(studio.status(cmd), EntryStatus::Skipped);
    assert!(engine.incident_with("commande", "").is_some());
}

// ------------------------------------------------------------------ modes et enchainements

#[test]
fn auto_chains_the_playlist_at_segue_points_and_journals_every_entry() {
    let studio = Studio::new();
    let ids = [(); 3].map(|()| studio.add(0.6).id());
    let engine = engine(&studio, PlayoutMode::Auto);
    engine.start().unwrap();
    engine.play_next();

    wait_until(
        || ids.iter().all(|id| played(&studio, *id)),
        6.0,
        "les trois elements doivent etre joues",
    );
    let of = |kind| -> Vec<i64> { engine.events().iter().filter(|e| e.kind == kind).map(|e| e.entry.id).collect() };
    wait_until(|| of(EntryEventKind::Ended).len() == 3, 1.0, "trois fins au journal");
    assert_eq!(of(EntryEventKind::Started), ids);
    let start = |id| studio.get(id).started_at_utc.unwrap();
    let spacing = start(ids[1]).since(start(ids[0]));
    // Le suivant demarre au segue (150 ms avant la fin) : les departs sont espaces d'environ 450 ms, pas 600.
    assert_close!(spacing.total_milliseconds(), 450.0, 120.0, "");
    assert!(engine.incidents().is_empty());
}

#[test]
fn assist_loads_the_next_entry_but_waits_for_the_operator() {
    let studio = Studio::new();
    let a = studio.add(0.5).id();
    let b = studio.add(0.5).id();
    let engine = engine(&studio, PlayoutMode::Assist);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| played(&studio, a), 4.0, "premier element joue");
    sleep_ms(600);
    assert_eq!(
        studio.status(b),
        EntryStatus::Loaded,
        "en ASSIST le suivant est pret mais ne part pas seul"
    );
    engine.play_next();
    wait_until(|| played(&studio, b), 4.0, "second element joue apres PlayNext");
}

#[test]
fn live_never_starts_anything_by_itself_even_at_a_hard_time() {
    let studio = Studio::new();
    let id = studio.playlist.append(hard(0.5, DateTime::utc_now().add_ms(300))).id();
    let engine = engine(&studio, PlayoutMode::Live);
    engine.start().unwrap();
    sleep_ms(1200);
    assert!(matches!(studio.status(id), EntryStatus::Queued | EntryStatus::Loaded));
    assert!(!engine.has(EntryEventKind::Started, id));
}

#[test]
fn hard_time_cuts_the_current_entry_and_starts_on_time() {
    let studio = Studio::new();
    let long_one = studio.add(5.0).id();
    let engine = engine(&studio, PlayoutMode::Auto);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.current().is_some(), 3.0, "element long a l'antenne");
    // L'heure fixe arrive alors que l'element long est deja a l'antenne : il ne peut pas etre deplace, il sera coupe.
    let hard_at = DateTime::utc_now().add_ms(1200);
    let news = studio.playlist.append(hard(0.5, hard_at)).id();
    let started = || Some(studio.get(news)).filter(|e| e.status == EntryStatus::Playing)?.started_at_utc;
    wait_until(|| started().is_some(), 4.0, "l'heure fixe doit demarrer");
    assert_close!(started().unwrap().since(hard_at).total_milliseconds(), 0.0, 150.0, "a l'heure");
    wait_until(|| engine.has(EntryEventKind::Cut, long_one), 2.0, "l'element coupe est termine");
    assert!(played(&studio, long_one));
}

#[test]
fn hard_time_reports_truncation_in_backtiming_before_it_happens() {
    let studio = Studio::new();
    studio.add(5.0);
    let engine = engine(&studio, PlayoutMode::Auto);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.current().is_some(), 3.0, "a l'antenne");
    studio.playlist.append(hard(0.5, DateTime::utc_now().add_ms(2000)));
    let announced = || {
        let backtiming = engine.last_backtiming();
        backtiming.conflicts.iter().any(|c| c.kind == ConflictKind::Truncation)
    };
    wait_until(announced, 3.0, "conflit de coupure annonce");
    engine.stop_all();
}

#[test]
fn missing_file_is_skipped_with_an_incident_and_the_next_one_plays() {
    let studio = Studio::new();
    let dir = std::env::temp_dir();
    let missing = dir.join(format!("nexiste-pas-{}.wav", std::process::id()));
    let missing = studio.playlist.append(with_path(0.5, missing.to_string_lossy())).id();
    // Fichier existant mais vide : il passe la verification de presence.
    let present = dir.join(format!("vide-{}.wav", std::process::id()));
    std::fs::write(&present, b"").unwrap();
    studio.playlist.append(with_path(0.5, present.to_string_lossy()));
    let engine = studio.engine(PlayoutMode::Auto, fast(true));
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| studio.status(missing) == EntryStatus::Skipped, 3.0, "fichier manquant saute");
    wait_until(|| engine.incident_with("fichier", "").is_some(), 1.0, "incident de fichier");
    std::fs::remove_file(present).unwrap();
}

#[test]
fn corrupted_file_during_playback_moves_on_in_auto() {
    let studio = Studio::new();
    let bad = studio.playlist.append(with_path(0.5, "bad")).id(); // refuse a l'ouverture
    let next = studio.add(0.5).id();
    let engine = engine(&studio, PlayoutMode::Auto);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| played(&studio, next), 4.0, "le suivant doit jouer malgre le fichier corrompu");
    assert_eq!(studio.status(bad), EntryStatus::Error);
    assert!(engine.incident_with("fichier", "").is_some());
}

#[test]
fn mode_switch_is_hot_and_does_not_touch_the_audio() {
    let studio = Studio::new();
    studio.add(2.0);
    studio.add(0.5);
    let engine = engine(&studio, PlayoutMode::Auto);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.current().is_some(), 3.0, "a l'antenne");
    let before = engine.current_position();
    engine.set_mode(PlayoutMode::Assist);
    sleep_ms(300);
    assert!(engine.current().is_some());
    assert!(engine.current_position() > before);
    engine.set_mode(PlayoutMode::Live);
    engine.set_mode(PlayoutMode::Auto);
    assert_eq!(engine.mode(), PlayoutMode::Auto);
}

// ------------------------------------------------------------------ reprise

#[test]
fn resume_at_current_time_skips_what_is_past_and_starts_inside_the_right_entry() {
    let studio = Studio::new();
    let past = [
        studio.playlist.append(hard(0.5, DateTime::utc_now().add_ms(-2000))).id(), // -2.0 -> -1.65
        studio.add(0.5).id(),                                                      // -1.65 -> -1.3
        studio.add(0.5).id(),                                                      // -1.3 -> -0.95
    ];
    let target = studio.add(5.0).id(); // -0.95 -> ... : c'est lui qui devrait etre a l'antenne
    let engine = engine(&studio, PlayoutMode::Auto);
    engine.start().unwrap();
    engine.resume_at_current_time(Some(ms(200)), false);
    wait_until(|| studio.status(target) == EntryStatus::Playing, 3.0, "reprise sur le bon element");
    assert!(past.iter().all(|id| studio.status(*id) == EntryStatus::Skipped));
    assert_contains(studio.get(target).note.as_deref(), "reprise");
    wait_until(|| engine.incident_with("reprise", "").is_some(), 1.0, "incident de reprise");
    sleep_ms(300);
    assert!(
        engine.current_position() > secs(1.0),
        "demarre a la position ecoulee (environ 0,95 s), pas au debut"
    );
}

#[test]
fn resume_on_an_empty_playlist_arms_the_automatic_start_of_the_next_added_entry() {
    // Prise d'antenne avant le chargement du log (demarrage serveur) : rien a reprendre, mais des qu'un element arrive, l'AUTO doit partir tout seul. Sans cela le serveur resterait
    // muet avec une playlist pleine.
    let studio = Studio::new();
    let engine = engine(&studio, PlayoutMode::Auto);
    engine.start().unwrap();
    engine.resume_at_current_time(Some(ms(100)), false);
    wait_until(|| engine.incident_with("reprise", "").is_some(), 3.0, "incident de reprise a vide");
    assert_eq!(
        engine.incident_with("reprise", "").unwrap().message,
        "rien à reprendre : playlist vide, démarrage automatique du prochain élément",
        "ce texte s'affiche dans l'administration et au poste"
    );
    sleep_ms(200);
    let a = studio.add(3.0).id();
    wait_until(
        || studio.status(a) == EntryStatus::Playing,
        3.0,
        "demarrage automatique apres ajout",
    );
    wait_until(|| engine.current_id() == Some(a), 2.0, "element courant publie");
    wait_until(|| engine.has(EntryEventKind::Started, a), 2.0, "evenement de depart publie");
}

#[test]
fn fade_and_stop_commands_end_the_current_entry_as_cut() {
    let studio = Studio::new();
    let a = studio.add(3.0).id();
    let engine = engine(&studio, PlayoutMode::Auto);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.current().is_some(), 3.0, "a l'antenne");
    engine.fade_current(Some(ms(200)));
    wait_until(|| played(&studio, a), 3.0, "fondu termine");
    wait_until(|| engine.has(EntryEventKind::Cut, a), 1.0, "fin par coupure au journal");
    wait_until(|| engine.current().is_none(), 1.0, "plus rien a l'antenne");
}

#[test]
fn resume_never_starts_a_future_hard_time_early_and_what_follows_it_waits_for_it() {
    // Complement ADR-0011 du 2026-09-27 : plus d'auto float devant une heure fixe. Ce qui la suit attend qu'elle soit partie ; sans source de bouche-trou (studio local), le trou reste
    // un silence et un incident de reprise le dit.
    let studio = Studio::new();
    let top = studio
        .playlist
        .append(hard(0.5, DateTime::utc_now().plus(secs(23.0 * 3600.0))))
        .id();
    let following = studio.add(3.0).id();
    let engine = engine(&studio, PlayoutMode::Auto);
    engine.start().unwrap();
    engine.resume_at_current_time(Some(ms(100)), false);
    let waits = || engine.incident_with("reprise", "attend son heure").is_some();
    wait_until(waits, 3.0, "incident de reprise");
    sleep_ms(500);
    assert!(
        engine.current().is_none(),
        "rien ne part avant l'heure fixe, ni elle ni ce qui la suit"
    );
    assert!(matches!(studio.status(top), EntryStatus::Queued | EntryStatus::Loaded));
    assert_eq!(
        studio.status(following),
        EntryStatus::Queued,
        "jamais prechargee avant que l'heure fixe soit partie"
    );
    assert_eq!(
        crate::common::ids(&studio.playlist),
        [top, following],
        "l'ordre de la playlist fait foi"
    );
}

// ------------------------------------------------------------------ un bus par player (carte son par player, ADR-0023)

#[test]
fn players_can_sit_on_distinct_buses_and_the_snapshot_tells_which_slot_holds_each_entry() {
    let studio = Studio::new();
    let bus_b = studio.audio.create_bus("test-B").unwrap();
    studio.audio.open_output(&bus_b, &null_output(10)).unwrap();
    let a = studio.add(0.6).id();
    let b = studio.add(0.6).id();
    let options = AutomationOptions {
        hard_fade: ms(100),
        player_buses: vec![studio.bus.clone(), bus_b],
        ..options(2)
    };
    let engine = studio.engine(PlayoutMode::Assist, options);
    assert!(engine.snapshot().slot_entries.is_none(), "aucun slot avant start");
    engine.start().unwrap();
    let slots = || engine.snapshot().slot_entries.unwrap();
    assert_eq!(slots().len(), 2, "exactement deux players : slot 0 = player A, slot 1 = player B");
    engine.play_next();
    wait_until(|| slots().contains(&Some(a)), 4.0, "le premier element occupe un slot");
    let both = || {
        let slots = slots();
        slots.contains(&Some(b)) && slots.contains(&Some(a)) // deux lignes, deux players : jamais le meme
    };
    wait_until(both, 4.0, "le suivant est precharge dans l'autre slot");
}

// ------------------------------------------------------------------ commandes d'un deck

#[test]
fn stop_entry_cuts_only_that_line_and_in_assist_nothing_restarts() {
    let studio = Studio::new();
    let a = studio.add(5.0).id();
    let b = studio.add(5.0).id();
    let engine = engine(&studio, PlayoutMode::Assist);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.current_id() == Some(a), 3.0, "A a l'antenne");
    engine.stop_entry(b);
    sleep_ms(250);
    assert_eq!(
        engine.current_id(),
        Some(a),
        "STOP sur une ligne qui ne joue pas ne touche pas l'antenne"
    );
    engine.stop_entry(a);
    wait_until(|| studio.get(a).is_done(), 3.0, "A coupe");
    sleep_ms(400);
    assert!(engine.current().is_none(), "en ASSIST rien ne repart apres un STOP de deck");
    assert_eq!(studio.status(b), EntryStatus::Loaded, "B reste pret pour l'operateur");
    assert!(engine.has(EntryEventKind::Cut, a));
}

#[test]
fn fade_entry_fades_only_that_line() {
    let studio = Studio::new();
    let a = studio.add(5.0).id();
    studio.add(5.0);
    let engine = engine(&studio, PlayoutMode::Assist);
    engine.start().unwrap();
    engine.play_next();
    wait_until(|| engine.current_id() == Some(a), 3.0, "A a l'antenne");
    engine.fade_entry(a, Some(ms(200)));
    wait_until(|| studio.get(a).is_done(), 3.0, "A fondu");
    sleep_ms(300);
    assert!(engine.has(EntryEventKind::Cut, a));
    assert!(engine.current().is_none());
}

#[test]
fn stop_entry_before_the_player_really_started_frees_the_slot_instead_of_leaving_a_ghost() {
    let studio = Studio::new();
    let slow = format!("slow:700:{}", FMT.sample_rate * 5);
    let a = studio.playlist.append(with_path(5.0, slow)).id();
    let b = studio.add(5.0).id();
    let engine = engine(&studio, PlayoutMode::Assist);
    engine.start().unwrap();
    engine.play_next();
    let engaged = || studio.status(a) == EntryStatus::Playing;
    wait_until(engaged, 3.0, "A engage (lecteur encore en chargement)");
    sleep_ms(100);
    engine.stop_entry(a);
    wait_until(|| played(&studio, a), 3.0, "A termine sans attendre le thread audio");
    wait_until(|| engine.has(EntryEventKind::Cut, a), 1.0, "coupure au journal");
    sleep_ms(1000);
    assert!(engine.current().is_none(), "pas de slot fantome");
    assert_eq!(studio.status(b), EntryStatus::Loaded, "B est pret dans un slot libre");
    engine.play_next();
    wait_until(|| engine.current_id() == Some(b), 3.0, "B demarre normalement apres");
}
