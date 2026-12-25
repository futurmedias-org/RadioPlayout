//! Voice tracks cote serveur (`VoiceTrackServiceTests`) : enregistrement, insertion dans le log, purge, liste.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use chrono::TimeDelta;
use radio_contracts::{CuePointsDto, DateTime, ItemKind, LogHourDto, RegisterVoiceTrackRequest, VoiceTrackDto};
use radio_server_core::scheduling::scheduling_service::Author;
use radio_server_core::voice_tracking::{MAX_RECORDED_BY_LENGTH, read_wav_format, safe_segment};
use radio_server_data::{LogEntryRow, LogHourRow, MediaItem, PlaylistEntryRow, hash_path, params};

use crate::common::{TempDir, invalid, refused};
use crate::data::{Voices, add_category, cues, departures, media, update_hour, wav, wav_of};

fn t0() -> DateTime {
    DateTime::utc(2026, 9, 21, 10, 0, 0)
}

fn recorded_at() -> DateTime {
    DateTime::utc(2026, 9, 21, 9, 30, 0)
}

fn request(v: &Voices, ms: i32, title: &str, at: DateTime) -> RegisterVoiceTrackRequest {
    RegisterVoiceTrackRequest {
        file_name: "vt test.wav".into(),
        cues: cues(150, ms - 250, Some(ms - 1500), Some(800)),
        recorded_by: "Marc".into(),
        title: title.into(),
        ..v.take(ms, at)
    }
}

fn file_name(track: &VoiceTrackDto) -> &str {
    Path::new(&track.file_path).file_name().unwrap().to_str().unwrap()
}

fn exists(track: &VoiceTrackDto) -> bool {
    std::fs::exists(&track.file_path).unwrap()
}

async fn item(v: &Voices, id: i64) -> Option<MediaItem> {
    let mut db = v.context();
    db.query::<MediaItem>().filter("`Id` = ?", params![id]).first().await.unwrap()
}

#[tokio::test]
async fn register_writes_the_file_and_creates_the_media_item_with_its_cues() {
    let v = Voices::new().await;
    let category = add_category(&mut v.context(), v.station_id, "VT", "Voice tracks", ItemKind::Voicetrack).await;
    let svc = v.service();
    let previous = v.jingle_id - 120; // le premier titre
    let first = RegisterVoiceTrackRequest {
        previous_media_item_id: Some(previous),
        previous_cues: Some(cues(0, 200_000, Some(190_000), Some(2000))),
        ..request(&v, 12_000, "VT test", recorded_at())
    };

    let dto = svc.register(&first, wav(12_000).as_slice(), false).await.unwrap();

    assert!(dto.media_item_id > 0);
    assert_eq!((&*dto.title, &*dto.recorded_by), ("VT test", "Marc"));
    assert_eq!((dto.recorded_at_utc, dto.duration_ms), (recorded_at(), 12_000));
    assert_eq!(dto.cues, cues(150, 11_750, Some(10_500), Some(800)));
    let folder = v.dir.join("RADIO/2026/09");
    assert_eq!(Path::new(&dto.file_path).parent(), Some(&*folder));
    assert_eq!(file_name(&dto), "20260921-093000-vt_test.wav");
    let size = std::fs::metadata(&dto.file_path).unwrap().len();
    assert_eq!(size, 44 + 12_000 * 48 * 2, "entete RIFF + 12 s de PCM 16 bits mono 48 kHz");
    assert_eq!(v.files().len(), 1, "ecriture atomique : pas de fichier temporaire residuel");

    let m = item(&v, dto.media_item_id).await.unwrap();
    assert_eq!((m.kind, &*m.artist), (ItemKind::Voicetrack, "Voice track"));
    assert_eq!(m.comment.as_deref(), Some("VT par Marc"));
    assert_eq!(m.category_id, Some(category), "la categorie VT existe pour cette station");
    assert_eq!(m.file_path_hash, hash_path(&dto.file_path));
    assert_eq!(m.file_size, size as i64);
    assert!(m.search_text.contains("vt test") && m.search_text.contains("marc"));
    assert_eq!(m.added_at, recorded_at());
    let marks = (m.cue_in_ms, m.cue_out_ms, m.segue_ms, m.fade_out_ms);
    assert_eq!(marks, (Some(150), Some(11_750), Some(10_500), Some(800)));
    assert_eq!((m.sample_rate, m.channels), (Some(48_000), Some(1)));

    // Par defaut, le titre precedent en mediatheque n'est pas modifie : le VT ne revise que l'instance dans le log.
    let title = item(&v, previous).await.unwrap();
    assert_eq!((title.kind, title.segue_ms, title.fade_out_ms), (ItemKind::Music, None, None));

    // Deuxieme VT a la meme seconde : nom de fichier suffixe, pas d'ecrasement.
    let again = RegisterVoiceTrackRequest {
        duration_ms: 3_000,
        cues: cues(150, 2_750, Some(1_500), Some(800)),
        ..first
    };
    let second = svc.register(&again, wav(3_000).as_slice(), true).await.unwrap();
    assert_eq!(file_name(&second), "20260921-093000-vt_test-2.wav");
    let title = item(&v, previous).await.unwrap();
    assert_eq!(
        (title.segue_ms, title.fade_out_ms),
        (Some(190_000), Some(2000)),
        "application explicite demandee"
    );

    // Marqueurs incoherents : refus, aucun fichier ecrit.
    let bad = RegisterVoiceTrackRequest {
        cues: cues(5000, 4000, None, None),
        ..request(&v, 12_000, "VT test", recorded_at())
    };
    assert!(invalid(svc.register(&bad, wav(1000).as_slice(), false).await).contains("incohérents"));
    assert_eq!(v.files().len(), 2);
}

async fn default_hour(v: &Voices) -> LogHourDto {
    v.scheduling().create_default_programming(v.station_id, "STD").await.unwrap();
    v.generate(t0(), 1, 1).await
}

#[tokio::test]
async fn insert_into_a_planned_hour_places_the_vt_after_the_target_and_revises_the_previous_segue() {
    let v = Voices::new().await;
    let station = v.station_id;
    let hour = default_hour(&v).await;
    let n = hour.entries.len();
    let target = &hour.entries[2];
    assert_eq!(target.kind, ItemKind::Music);
    let old_segue = target.cues.segue_ms.unwrap();

    let svc = v.service();
    let vt = v.register(&request(&v, 12_000, "VT test", recorded_at())).await;
    let revised = CuePointsDto {
        segue_ms: Some(old_segue - 6000),
        fade_out_ms: Some(2000),
        ..target.cues.clone()
    };
    let after = svc.insert_into_log(station, target.id, vt.media_item_id, Some(&revised), None, None, None);
    let after = after.await.unwrap().unwrap();

    let e = &after.entries;
    assert_eq!(e.len(), n + 1);
    assert_eq!(e[2].id, target.id);
    assert_eq!((e[3].media_item_id, e[3].kind), (Some(vt.media_item_id), ItemKind::Voicetrack));
    assert_eq!(e[3].cues, vt.cues);
    assert_eq!(e[3].air_length_ms, 10_500 - 150, "du cue-in au segue");
    assert_eq!(e[3].source_label.as_deref(), Some("VT"));
    assert_eq!(e[3].note.as_deref(), Some("voice track inséré à la main"));
    assert_eq!(e[3].timing, 0);

    // Ligne precedente revisee : segue avance, fondu de la session, temps d'antenne raccourci en consequence.
    assert_eq!((e[2].cues.segue_ms, e[2].cues.fade_out_ms), (Some(old_segue - 6000), Some(2000)));
    assert_eq!(e[2].air_length_ms, target.air_length_ms - 6000);

    // Positions et heures projetees recalculees.
    assert!(e.iter().map(|e| e.position).eq(0..n as i32 + 1));
    assert!(departures(&after).is_sorted());
    for i in [2, 3] {
        assert_eq!(e[i + 1].scheduled_at_utc, e[i].scheduled_at_utc.add_ms(e[i].air_length_ms.into()));
    }
    assert_eq!(e[0].scheduled_at_utc, t0(), "l'heure fixe d'ouverture est conservee");
    assert!(
        (hour.planned_ms - 6000..=hour.planned_ms + 10_350).contains(&after.planned_ms),
        "un VT de 10,35 s ajoute, 6 s retirees au precedent, le reste absorbe par les reperes souples"
    );
    let mut conflicts = after.conflicts.iter();
    assert!(conflicts.any(|c| c.message.starts_with("Voice track inséré à la main") && c.position == Some(3)));
    assert_eq!(after.state, 0);

    // Persistance : relecture identique, la ligne VT reference bien le MediaItem.
    assert_eq!(v.hour(t0()).await.entries, after.entries);

    // Ligne inconnue : rien ne change.
    let insert = async |line, voice| svc.insert_into_log(station, line, voice, None, None, None, None).await;
    assert_eq!(insert(999_999, vt.media_item_id).await.unwrap(), None);
    // Pas un voice track : refus.
    let music = target.media_item_id.unwrap();
    assert!(invalid(insert(target.id, music).await).contains("n'est pas un voice track"));

    // Heure deja chargee dans la playlist : refus explicite.
    v.update_hour(t0(), "`State` = 1").await;
    assert!(refused(insert(target.id, vt.media_item_id).await).contains("déjà chargée"));
    assert_eq!(v.hour(t0()).await.entries.len(), n + 1, "rien n'a ete insere");
}

#[tokio::test]
async fn purge_removes_only_unreferenced_vts_older_than_the_retention() {
    let v = Voices::new().await;
    let station = v.station_id;
    let svc = v.service();
    let now = DateTime::utc_now();
    let old = async |days, title| v.register(&request(&v, 2000, title, now - TimeDelta::days(days))).await;
    let free = old(40, "vieux libre").await;
    let in_log = old(41, "vieux dans le log").await;
    let in_playlist = old(42, "vieux dans la playlist").await;
    let recent = old(2, "récent").await;
    let mut hour = LogHourRow {
        station_id: station,
        hour_start_utc: t0(),
        entries: vec![LogEntryRow {
            station_id: station,
            media_item_id: Some(in_log.media_item_id),
            kind: ItemKind::Voicetrack,
            title: "x".into(),
            file_path: in_log.file_path.clone(),
            duration_ms: 1000,
            scheduled_at_utc: t0(),
            ..Default::default()
        }],
        ..Default::default()
    };
    v.context().add(&mut hour).await.unwrap();
    let mut line = PlaylistEntryRow {
        id: 1,
        station_id: station,
        media_item_id: Some(in_playlist.media_item_id),
        kind: ItemKind::Voicetrack,
        title: "y".into(),
        file_path: in_playlist.file_path.clone(),
        duration_ms: 1000,
        ..Default::default()
    };
    v.context().add(&mut line).await.unwrap();

    let month = TimeDelta::days(30);
    assert_eq!(svc.purge(station, month).await.unwrap(), 1);
    assert_eq!([&free, &in_log, &in_playlist, &recent].map(exists), [false, true, true, true]);
    let mut db = v.context();
    let left = db.query::<MediaItem>().filter("`Kind` = ?", params![ItemKind::Voicetrack.value()]);
    let left: Vec<i64> = left.columns("`Id`").await.unwrap();
    let expected = [&in_log, &in_playlist, &recent].map(|t| t.media_item_id);
    assert_eq!(HashSet::from_iter(left), HashSet::from(expected));
    assert_eq!(svc.purge(station, month).await.unwrap(), 0, "deja purge");
    assert_eq!(
        svc.purge(station, TimeDelta::zero()).await.unwrap(),
        1,
        "retention nulle : le recent non reference part aussi"
    );
}

#[tokio::test]
async fn list_returns_the_vts_recorded_in_the_period_in_chronological_order() {
    let v = Voices::new().await;
    let (svc, station) = (v.service(), v.station_id);
    let [d1, d2, d3] = [20, 21, 22].map(|day| DateTime::utc(2026, 9, day, 8, 0, 0));
    let register = async |at, who: &str, title| {
        let take = RegisterVoiceTrackRequest {
            recorded_by: who.into(),
            ..request(&v, 2000, title, at)
        };
        v.register(&take).await
    };
    let b = register(d2, "Léa", "B").await;
    let a = register(d1, "Marc", "A").await;
    let c = register(d3, "Marc", "C").await;

    let list = async |station, from, to| svc.list(station, from, to).await.unwrap();
    let all = list(station, d1, d3 + TimeDelta::seconds(1)).await;
    assert_eq!(all, [a.clone(), b.clone(), c]);
    assert_eq!((&*all[1].recorded_by, all[1].recorded_at_utc), ("Léa", d2));

    assert_eq!(list(station, d1, d3).await, [a, b.clone()]);
    assert_eq!(list(station, d2, d2 + TimeDelta::hours(1)).await, [b]);
    assert_eq!(list(station + 1, d1, d3 + TimeDelta::days(1)).await, [], "autre station");
    // Les titres musicaux ne sont jamais listes.
    let ever = DateTime::utc(9999, 12, 31, 23, 59, 59);
    assert_eq!(list(station, DateTime::MIN, ever).await.len(), 3);
}

#[tokio::test]
async fn register_never_overwrites_nor_deletes_a_temporary_file_it_did_not_create() {
    // Un .tmp etranger sur le nom vise (enregistrement concurrent encore ouvert, ou reste d'un plantage) : le service passe au nom suivant et laisse ce fichier intact,
    // meme apres une erreur de son cote.
    let v = Voices::new().await;
    let folder = "RADIO/2026/09/20260921-093000-vt_test";
    let concurrent = v.dir.write(&format!("{folder}.wav.tmp"), [1, 2, 3]);
    let leftover = v.dir.write(&format!("{folder}-2.wav.tmp"), [9, 9, 9]);
    let take = request(&v, 2000, "VT test", recorded_at());

    let dto = v.register(&take).await;
    // Echec apres reservation (contenu vide) : seul le .tmp du service est nettoye.
    let empty: &[u8] = &[];
    assert!(invalid(v.service().register(&take, empty, false).await).contains("vide"));

    assert_eq!(
        file_name(&dto),
        "20260921-093000-vt_test-3.wav",
        "les noms 1 et 2 sont reserves par des .tmp etrangers"
    );
    assert_eq!(std::fs::read(&concurrent).unwrap(), [1, 2, 3], "ni ecrase ni supprime");
    assert_eq!(std::fs::read(&leftover).unwrap(), [9, 9, 9], "ni ecrase ni supprime");
    let expected = [concurrent, leftover, dto.file_path.into()];
    assert_eq!(HashSet::from_iter(v.files()), HashSet::from(expected));
}

#[tokio::test]
async fn register_bounds_the_author_so_the_comment_column_never_overflows() {
    let v = Voices::new().await;
    let take = RegisterVoiceTrackRequest {
        recorded_by: format!("  {}  ", "x".repeat(500)),
        ..request(&v, 2000, "VT test", recorded_at())
    };
    let dto = v.register(&take).await;
    assert_eq!(dto.recorded_by, "x".repeat(MAX_RECORDED_BY_LENGTH));
    let m = item(&v, dto.media_item_id).await.unwrap();
    assert_eq!(m.comment.unwrap(), format!("VT par {}", dto.recorded_by));
    assert!(m.search_text.len() <= 768);
}

#[tokio::test]
async fn purge_never_touches_voicetracks_stored_outside_the_vt_root() {
    // Un voice track issu d'un scan pointe vers la mediatheque de l'utilisateur : la purge ne doit ni supprimer son fichier ni sa ligne, meme vieux et non reference.
    let v = Voices::new().await;
    let svc = v.service();
    let long_ago = DateTime::utc_now() - TimeDelta::days(400);
    let elsewhere = TempDir::new("vt-ext");
    let external = elsewhere.write("importe.wav", wav(100));
    let external = external.to_str().unwrap();
    let mut scanned = MediaItem {
        artist: "Voice track".into(),
        added_at: long_ago,
        ..media(v.station_id, ItemKind::Voicetrack, external, "VT importé", 100)
    };
    v.context().add(&mut scanned).await.unwrap();
    let owned = v.register(&request(&v, 2000, "vieux libre", long_ago)).await;
    assert!(svc.is_under_root(&owned.file_path));
    assert!(!svc.is_under_root(external));
    assert!(!svc.is_under_root(&v.dir.text()), "la racine elle-meme n'est pas un fichier VT");

    let purged = svc.purge(v.station_id, TimeDelta::days(30)).await.unwrap();
    assert_eq!(purged, 1, "seul le VT range sous la racine est purge");
    assert!(std::fs::exists(external).unwrap() && !exists(&owned));
    assert!(item(&v, scanned.id).await.is_some());
    assert!(item(&v, owned.media_item_id).await.is_none());
}

#[test]
fn safe_segment_and_wav_header_helpers() {
    assert_eq!(
        safe_segment("Tubes Été / ../x", "vt"),
        "Tubes_Ete___.._x",
        "un seul segment : accents retires, separateurs remplaces, jamais de remontee de dossier"
    );
    assert_eq!(safe_segment("..", "vt"), "vt");
    assert_eq!(safe_segment("  ", "station"), "station");
    assert_eq!(safe_segment("Morning-Show_2026", "vt"), "Morning-Show_2026");

    let dir = TempDir::new("vt-wav");
    let format = |bytes: Vec<u8>| {
        let read = read_wav_format(&dir.write("a.wav", bytes));
        (read.sample_rate, read.channels, read.bits)
    };
    assert_eq!(format(wav_of(10, 44_100, 2)), (Some(44_100), Some(2), Some(16)));
    assert_eq!(format(vec![1, 2, 3]), (None, None, None));
}

// ------------------------------------------------------------------ defauts du C# corriges

/// L'heure change entre la lecture et l'ecriture d'une voix (autre poste, chargement) : la voix est refusee et rien n'est ecrase, dans le log comme dans la playlist.
#[tokio::test]
async fn a_voice_is_refused_when_its_hour_changed_since_it_was_read() {
    let v = Voices::new().await;
    let station = v.station_id;
    let hour = default_hour(&v).await;
    let target = hour.entries[2].id;
    let vt = v.register(&request(&v, 12_000, "VT test", recorded_at())).await;
    for (change, why) in [
        ("`Version` = `Version` + 1", "a été modifiée entre-temps"),
        ("`State` = 1", "chargée dans la playlist"),
    ] {
        let before = v.hour(t0()).await;
        let mut other = v.context();
        other.begin_transaction().await.unwrap();
        update_hour(&mut other, t0(), change).await;
        let (svc, voice) = (v.service(), vt.media_item_id);
        let insert = tokio::spawn(async move { svc.insert_into_log(station, target, voice, None, None, None, None).await });
        tokio::time::sleep(Duration::from_millis(500)).await;
        other.commit().await.unwrap();
        let refusal = refused(insert.await.unwrap());
        assert!(refusal.contains(why), "{change} : {refusal}");
        assert_eq!(v.hour(t0()).await.entries, before.entries, "{change}");
    }
    // Relue, l'heure accepte la voix.
    v.update_hour(t0(), "`State` = 0").await;
    let again = v.service();
    let again = again.insert_into_log(station, target, vt.media_item_id, None, None, None, None);
    let again = again.await.unwrap().unwrap();
    assert_eq!(again.entries.len(), hour.entries.len() + 1);
    let edit = v.scheduling();
    let removed = edit.remove_entry(station, again.entries[3].id, Author { by: None, from: None }, None);
    assert_eq!(removed.await.unwrap().entries.len(), hour.entries.len());
}

/// Des prises simultanees de meme nom et de meme seconde gardent chacune leur fichier.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_takes_of_the_same_name_never_overwrite_each_other() {
    let v = Voices::new().await;
    let takes = (0..60).map(|i| {
        let (svc, take) = (v.service(), request(&v, 2000 + i, &format!("Prise {i}"), recorded_at()));
        tokio::spawn(async move {
            let bytes = wav(take.duration_ms);
            let track = svc.register(&take, bytes.as_slice(), false).await.unwrap();
            (track, bytes.len())
        })
    });
    let mut paths = HashSet::new();
    for take in takes.collect::<Vec<_>>() {
        let (track, size) = take.await.unwrap();
        let written = std::fs::metadata(&track.file_path).unwrap().len();
        assert_eq!(written as usize, size, "{}", track.title);
        assert!(paths.insert(track.file_path.clone()), "{} : nom deja pris", track.file_path);
    }
    assert_eq!(v.files().len(), 60);
}
