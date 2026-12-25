//! Voix preparees a l'avance par l'API (contrat 1.13) : portage de `VoiceTracking/VoiceSlotApiTests.cs`. Le service est prouve avec `radio-server-core`.

use radio_contracts::{
    ClockSlotDto, ClockSlotKind, DateTime, ItemKind, LogHourDto, VoiceDuckDto, VoiceTrackPlacementDto, VoiceTrackScheduleDto,
    VoiceTrackScheduleItemDto, VoiceTrackScheduleKind, VoiceTrackScheduleState,
};
use radio_server_core::grid_time::find_time_zone;
use radio_server_data::{LogEntryRow, LogHourRow};
use serde_json::{Value, json};

use crate::common::wire::Answer;
use crate::common::{Http, audit};
use crate::library_station::{LibraryStation, add_station_named, clock, fill, fill_until, hours, item, marker, seeded, slot, source, week};
use crate::{Desk, MAIN, S, ahead, at, set_state};

const OPENING_LABEL: &str = "VT d'ouverture";
const OPENING_MS: i32 = 15_000;

/// Une horloge « VT » sur toute la grille : top fixe, jingle, emplacement « VT d'ouverture » (15 s), remplissage jusqu'a :30, repere souple a :30, emplacement
/// sans libelle (20 s par defaut), remplissage jusqu'a la fin de l'heure. Deux heures sont programmees, dans deux jours (jamais commencees pendant le test).
struct World {
    st: LibraryStation,
    desk: Desk,
    hour: DateTime,
}

impl World {
    async fn new() -> Self {
        let st = LibraryStation::new().await;
        let half = 30 * 60_000;
        let opening = ClockSlotDto {
            duration_ms: Some(OPENING_MS),
            ..slot(2, ClockSlotKind::VoiceTrack, OPENING_LABEL)
        };
        let unnamed = ClockSlotDto {
            label: None,
            ..slot(5, ClockSlotKind::VoiceTrack, "")
        };
        let slots = vec![
            marker(0, 0, 1),
            item(1, "Jingle", st.jingle),
            opening,
            fill_until(3, "Musique", source(st.music), half),
            marker(4, half, 2),
            unnamed,
            fill(6, "Musique", source(st.music)),
        ];
        let clock = clock(st.id, "VT", "Horloge avec voix", slots);
        let clock = st.service().save_clock(&clock, None).await.unwrap().id;
        st.service().set_grid(st.id, &week(clock, MAIN)).await.unwrap();
        let hour = ahead(48);
        st.generate(hour, 2, &seeded(3)).await;
        World {
            desk: Desk::start(st.db()).await,
            st,
            hour,
        }
    }

    /// La date de l'heure, a Paris.
    fn date(&self) -> String {
        let local = self.hour.in_zone(find_time_zone(Some("Europe/Paris")));
        local.date().format("%Y-%m-%d").to_string()
    }

    /// Les voix de l'heure, telles que le poste les liste.
    async fn items(&self, http: &Http) -> Vec<VoiceTrackScheduleItemDto> {
        let target = format!("{S}/log/voicetracks?date={}&days=1", self.date());
        let schedule: VoiceTrackScheduleDto = http.get(&target).await.dto();
        assert_eq!((schedule.station_code.as_str(), schedule.days.len()), ("RADIO", 1));
        let hours = schedule.days.into_iter().flat_map(|d| d.hours);
        hours.flat_map(|h| h.items).filter(|i| i.hour_start_utc == self.hour).collect()
    }

    /// L'emplacement vide d'une heure de log.
    async fn empty_slot(&self, hour: DateTime) -> i64 {
        let hour = self.st.hour(hour).await;
        hour.entries
            .iter()
            .find(|e| e.is_empty_voice_slot())
            .expect("emplacement absent")
            .id
    }
}

/// WAV PCM 16 bits mono 48 kHz de silence.
fn wav(ms: i32) -> Vec<u8> {
    let size = ms * 48 * 2;
    let mut bytes = [b"RIFF".as_slice(), &(36 + size).to_le_bytes(), b"WAVEfmt ", &16i32.to_le_bytes()].concat();
    bytes.extend([1i16, 1].map(i16::to_le_bytes).concat());
    bytes.extend([48_000i32, 96_000].map(i32::to_le_bytes).concat());
    bytes.extend([2i16, 16].map(i16::to_le_bytes).concat());
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    bytes.resize(44 + size as usize, 0);
    bytes
}

/// Une prise du poste : le WAV et son plan, avec ce que `more` ajoute (emplacement vise, marqueurs revises du precedent).
async fn send_voice(http: &Http, ms: i32, title: &str, more: Value) -> Answer {
    const LIMIT: &str = "limite-du-poste";
    let mut meta = json!({
        "stationId": 0, "fileName": "prise.wav", "durationMs": ms, "recordedBy": "Julie", "recordedAtUtc": at(DateTime::utc_now()), "title": title,
        "cues": { "cueInMs": 150, "cueOutMs": ms - 250, "segueMs": ms - 1500, "fadeInMs": 0, "gainDb": 0.0 },
        "duck": { "duckDb": -10.0, "downMs": 400, "upMs": 800 },
    });
    meta.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let head = format!(
        "--{LIMIT}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Disposition: form-data; name=meta\r\n\r\n{meta}\r\n\
         --{LIMIT}\r\nContent-Type: audio/wav\r\nContent-Disposition: form-data; name=file; filename=prise.wav\r\n\r\n"
    );
    let body = [head.as_bytes(), &wav(ms), format!("\r\n--{LIMIT}--\r\n").as_bytes()].concat();
    let kind = format!("multipart/form-data; boundary=\"{LIMIT}\"");
    http.send("POST", &format!("{S}/voicetracks"), &kind, body).await
}

fn route(entry: i64) -> String {
    format!("{S}/log/entries/{entry}/voicetrack")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_lists_fills_records_again_clears_and_poses_free_voices_on_their_station() {
    let w = World::new().await;
    let julie = w.desk.login("julie").await;
    let items = w.items(&julie).await;
    assert_eq!(items.len(), 2);
    for item in &items {
        let expected = (VoiceTrackScheduleState::ToRecord, VoiceTrackScheduleKind::Slot, true);
        assert_eq!((item.state, item.kind, item.editable), expected);
    }
    let opening = items.iter().find(|i| i.label.as_deref() == Some(OPENING_LABEL)).unwrap();
    assert_eq!(opening.previous.as_ref().unwrap().title, "Jingle 0");
    assert_eq!(opening.next.as_ref().unwrap().kind, ItemKind::Music);
    let id = opening.log_entry_id;
    let line = |hour: &LogHourDto| hour.entries.iter().find(|e| e.id == id).unwrap().clone();

    // Remplir en un appel : depot du WAV et emplacement vise par son identifiant de ligne.
    let revised = json!({ "cueInMs": 0, "cueOutMs": 8000, "segueMs": 6500, "fadeOutMs": 2000, "gainDb": 0.0 });
    let more = json!({ "logEntryIdSlot": id, "previousCues": revised });
    let placed: VoiceTrackPlacementDto = send_voice(&julie, 10_000, "VT : ouverture", more).await.dto();
    assert_eq!(placed.track.recorded_by, "Julie");
    let hour = placed.hour.unwrap();
    let filled = line(&hour);
    assert_eq!(filled.media_item_id, Some(placed.track.media_item_id));
    assert_eq!(filled.voice_slot_ms, Some(OPENING_MS));
    let duck = VoiceDuckDto {
        duck_db: -10.0,
        down_ms: 400,
        up_ms: 800,
    };
    assert_eq!(filled.duck, Some(duck));
    assert_eq!(hour.entries[0].cues.segue_ms, Some(6500), "le jingle precedent est revise");

    // Reenregistrer avec un voice track deja depose (prise deposee seule, puis posee) ; puis vider.
    let retake: VoiceTrackPlacementDto = send_voice(&julie, 7_000, "VT : ouverture (2)", json!({})).await.dto();
    let refilled: LogHourDto = julie
        .put(&route(id), json!({ "mediaItemId": retake.track.media_item_id }))
        .await
        .dto();
    assert_eq!(line(&refilled).title, "VT : ouverture (2)");
    assert_eq!(
        refilled.entries[0].cues.segue_ms, None,
        "sans marqueurs revises, le jingle retrouve les siens"
    );
    let after = w.items(&julie).await;
    let state = after.iter().find(|i| i.log_entry_id == id).unwrap().state;
    assert_eq!(state, VoiceTrackScheduleState::Recorded);
    let cleared: LogHourDto = julie.delete(&route(id)).await.dto();
    assert!(line(&cleared).is_empty_voice_slot());

    // Voix libre, comme avant : apres une ligne d'une heure planifiee.
    let anchor = w.st.hour(w.hour).await.entries[3].id;
    let free: VoiceTrackPlacementDto = send_voice(&julie, 6_000, "VT libre", json!({ "logEntryIdBefore": anchor }))
        .await
        .dto();
    let free = &free.hour.unwrap().entries[4];
    assert_eq!(
        (free.kind, free.voice_slot_ms),
        (ItemKind::Voicetrack, None),
        "une voix libre n'est pas un emplacement"
    );

    for action in ["vt.register", "vt.slot.fill", "vt.slot.clear"] {
        let rows = audit(w.st.db(), action).await;
        assert!(rows.iter().any(|r| r.user == "julie"), "{action}");
    }
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_can_touch_nothing_else_in_the_log_nor_another_station_and_an_observer_only_reads() {
    let w = World::new().await;
    let (julie, visitor, prog) = (
        w.desk.login("julie").await,
        w.desk.login("visiteur").await,
        w.desk.login("prog").await,
    );
    let hour = w.st.hour(w.hour).await;
    let music = hour.entries.iter().find(|e| e.kind == ItemKind::Music).unwrap().id;
    let slot = w.empty_slot(w.hour).await;
    let (when, end) = (at(w.hour), at(w.hour + hours(1)));

    // Programmation generale : programmeur seulement.
    let generate = json!({ "fromUtc": when, "toUtc": end });
    for (target, body) in [
        (format!("entries/{music}/replace"), json!({})),
        (format!("entries/{music}/move"), json!({ "position": 0 })),
        (
            format!("hours/{when}/entries"),
            json!({ "position": 0, "mediaItemId": w.st.jingle }),
        ),
        ("generate".into(), generate),
        (format!("hours/{when}/regenerate"), json!({})),
    ] {
        assert_eq!(julie.post(&format!("{S}/log/{target}"), body).await.status, 403, "{target}");
    }
    // Retirer un emplacement change la structure de l'heure.
    julie.delete(&format!("{S}/log/entries/{slot}")).await.refusal(403);
    let import = julie
        .send("POST", &format!("{S}/log/hours/{when}/import"), "audio/x-mpegurl", "#EXTM3U")
        .await;
    assert_eq!(import.status, 403);
    let clocks = julie.get(&format!("{S}/clocks")).await.json();
    julie.put(&format!("{S}/clocks"), clocks[0].clone()).await.refusal(403);

    // Une autre station : ni lecture, ni ecriture ; une ligne d'une autre station visee par la route de RADIO : refusee.
    let other = add_station_named(w.st.db(), "AUTRE", "Autre radio").await;
    let mut row = LogHourRow {
        station_id: other,
        hour_start_utc: w.hour,
        ..Default::default()
    };
    w.st.context().add(&mut row).await.unwrap();
    let mut foreign = LogEntryRow {
        station_id: other,
        log_hour_id: row.id,
        kind: ItemKind::Voicetrack,
        voice_slot_ms: Some(OPENING_MS),
        scheduled_at_utc: w.hour,
        ..Default::default()
    };
    w.st.context().add(&mut foreign).await.unwrap();
    let theirs = format!("/api/stations/AUTRE/log/voicetracks?date={}", w.date());
    julie.get(&theirs).await.refusal(403);
    julie.delete(&route(foreign.id).replace("RADIO", "AUTRE")).await.refusal(403);
    julie.delete(&route(foreign.id)).await.refusal(400);

    // Refus lisibles : pas un emplacement (400), periode trop longue (400), heure chargee (409).
    let not_slot = julie.delete(&route(music)).await.refusal(400);
    assert!(not_slot.detail.unwrap().contains("pas un emplacement"));
    for period in [
        &*format!("date={}&days=15", w.date()),
        "from=2026-12-01&to=2026-12-20",
        "date=01/12/2026",
    ] {
        julie.get(&format!("{S}/log/voicetracks?{period}")).await.refusal(400);
    }
    set_state(w.st.db(), w.st.id, w.hour, 1).await;
    let locked = julie.delete(&route(slot)).await.refusal(409);
    assert!(locked.detail.unwrap().contains("déjà chargée"));
    send_voice(&julie, 5_000, "VT", json!({ "logEntryIdSlot": slot }))
        .await
        .refusal(409);
    let target = format!("{S}/log/voicetracks?from={0}&to={0}", w.date());
    let schedule: VoiceTrackScheduleDto = julie.get(&target).await.dto();
    let loaded = schedule.days[0].hours.iter().find(|h| h.hour_start_utc == w.hour).unwrap();
    assert!(!loaded.editable);

    // Observateur : lit, n'ecrit pas ; programmeur : remplit aussi.
    let two_days = format!("{S}/log/voicetracks?date={}&days=2", w.date());
    assert_eq!(visitor.get(&two_days).await.dto::<VoiceTrackScheduleDto>().days.len(), 2);
    let next = w.empty_slot(w.hour + hours(1)).await;
    visitor.delete(&route(next)).await.refusal(403);
    visitor.put(&route(next), json!({ "mediaItemId": 1 })).await.refusal(403);
    let placed: VoiceTrackPlacementDto = send_voice(&prog, 5_000, "VT", json!({ "logEntryIdSlot": next })).await.dto();
    let hour = placed.hour.unwrap();
    let filled = hour.entries.iter().find(|e| e.id == next).unwrap();
    assert_eq!(filled.media_item_id, Some(placed.track.media_item_id));
    w.desk.stop().await;
}
