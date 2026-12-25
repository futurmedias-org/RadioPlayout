//! Médiathèque, log et voix préparées sur le vrai serveur.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_automation::PlaylistEntry;
use radio_automation::voice_tracking::{VoiceTrackPlanResult, VoiceTrackTimeline};
use radio_client_core::api::api_client::ApiClient;
use radio_client_core::api::api_media_store::ApiMediaStore;
use radio_client_core::api::api_stores::{ApiCueStore, ApiLogStore, ApiVoiceTrackStore};
use radio_client_core::api::http_station_link::HttpStationLink;
use radio_client_core::api::media_localizer::{LocalizingCueStore, MediaLocalizer};
use radio_client_core::api::station_sync_feed::SyncSource;
use radio_client_core::cue_store::CueStore;
use radio_client_core::log_store::LogStore;
use radio_client_core::media_store::MediaStore;
use radio_client_core::runtime::Progress;
use radio_client_core::voice_track_store::VoiceTrackStore;
use radio_contracts::{
    AdCampaignDto, CategoryCreateRequest, ClockDto, ClockSlotDto, ClockSlotKind, CuePointsDto, DateTime, DateTimeKind,
    GenerationRequestDto, GridExceptionDto, ItemKind, LogListDto, ManualCuesDto, MediaCategoryMembershipRequest, MediaDeleteRequest,
    MediaMoveRequest, MediaQueryDto, MediaUpdateRequest, MediaUploadRequest, MusicTemplateDto, MusicTemplateSlotDto, VoiceDuckDto,
    VoiceOverlayDto, VoiceSlotFillRequest, VoiceTrackScheduleState, sync_domains,
};

use super::scratch::Scratch;
use super::server::{PASSWORD, Server};

const STATION: i32 = 1;
const HOUR_MS: i64 = 3_600_000;

async fn login(server: &Server, user: &str) -> Arc<ApiClient> {
    let api = ApiClient::new(server.url(), None);
    api.login(user, PASSWORD, Some("essai"), false).await.unwrap();
    api
}

fn status<T: std::fmt::Debug>(answer: radio_client_core::Result<T>) -> u16 {
    let error = answer.unwrap_err();
    error.api().unwrap_or_else(|| panic!("{error:?}")).status
}

fn next_hour(hours: i64) -> DateTime {
    let now = DateTime::utc_now().ticks();
    let hour = HOUR_MS * 10_000;
    DateTime::from_ticks(now - now % hour, DateTimeKind::Utc).add_ms(hours * HOUR_MS)
}

fn wav(tmp: &Scratch, name: &str, duration_ms: u32) -> String {
    let data = vec![1u8; usize::try_from(duration_ms).unwrap() * 96];
    let size = u32::try_from(data.len()).unwrap();
    let mut bytes = Vec::new();
    bytes.extend(b"RIFF");
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend(48_000u32.to_le_bytes());
    bytes.extend(96_000u32.to_le_bytes());
    bytes.extend(b"\x02\0\x10\0data");
    bytes.extend(size.to_le_bytes());
    bytes.extend(data);
    tmp.write(name, bytes).to_str().unwrap().to_owned()
}

fn take(tmp: &Scratch, name: &str, duration_ms: u32, previous_cues: Option<CuePointsDto>) -> VoiceTrackPlanResult {
    let ms = i32::try_from(duration_ms).unwrap();
    VoiceTrackPlanResult {
        voice_track: PlaylistEntry {
            kind: ItemKind::Voicetrack,
            title: format!("VT essai {name}"),
            file_path: wav(tmp, name, duration_ms),
            duration_ms: ms,
            cues: CuePointsDto {
                cue_out_ms: Some(ms),
                segue_ms: Some(ms),
                ..CuePointsDto::default()
            },
            ..PlaylistEntry::default()
        },
        previous_cues,
        timeline: VoiceTrackTimeline {
            recording_duration_ms: ms,
            previous_position_at_record_start_ms: None,
            next_start_offset_in_recording_ms: None,
        },
        warnings: Vec::new(),
    }
}

/// `LiveServerMediaMoveTests`, sans l'écran, et le reste de la médiathèque.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande le serveur C#"]
async fn the_post_moves_undoes_and_files_items_on_a_real_server() {
    let server = Server::one_station();
    let tmp = Scratch::new();
    let api = login(&server, "regie").await;
    let store = ApiMediaStore::new(api.clone(), "RADIO");
    let link = HttpStationLink::new(api.clone(), "RADIO");
    let media_version = async || link.get_sync().await.unwrap().versions[sync_domains::MEDIA];
    assert!(store.can_move_media() && store.can_upload() && store.deletes_for_good() && store.can_manage_categories());

    let categories = store.categories().await.unwrap();
    let id_of = |code: &str| categories.iter().find(|c| c.code == code).unwrap().id;
    let (music, jingles) = (id_of("MUSIC"), id_of("JINGLES"));
    let query = MediaQueryDto {
        category_id: Some(music),
        ..MediaQueryDto::default()
    };
    let page = store.page(&query).await.unwrap();
    assert_eq!((page.total, page.items.len()), (8, 8));
    let search = MediaQueryDto {
        text: Some("titre 3".to_owned()),
        ..MediaQueryDto::default()
    };
    assert_eq!(store.page(&search).await.unwrap().items[0].title, "Titre 3");
    let ids = vec![page.items[0].id, page.items[1].id];
    let before = store.detail(ids[0]).await.unwrap().unwrap();
    let version = media_version().await;

    // Déplacer : une version, le fichier ne bouge pas ; puis annuler.
    let moved = store
        .move_media(&MediaMoveRequest {
            ids: ids.clone(),
            category_id: Some(jingles),
            confirmed: true,
            ..MediaMoveRequest::default()
        })
        .await
        .unwrap();
    assert!(moved.applied && moved.moved == 2, "{moved:?}");
    let after = store.detail(ids[0]).await.unwrap().unwrap();
    assert_eq!((after.category_id, &after.file_path), (Some(jingles), &before.file_path));
    assert_eq!(media_version().await, version + 1, "deux éléments, une version");
    assert!(store.undo_move(&moved.undo.unwrap()).await.unwrap().applied);
    assert_eq!(store.detail(ids[0]).await.unwrap().unwrap().category_name, before.category_name);
    assert_eq!(media_version().await, version + 2);

    // Un dossier : créé, déplacé, reçoit sans toucher à la catégorie, se vide, disparaît.
    let folder = store.create_folder("Été +&é", None).await.unwrap();
    let inner = store.create_folder("Dedans", None).await.unwrap();
    let nested = store.move_folder(inner.id, Some(folder.id), true).await.unwrap();
    assert_eq!(nested.folder.unwrap().parent_id, Some(folder.id));
    let filed = store
        .move_media(&MediaMoveRequest {
            ids: ids.clone(),
            folder_id: Some(folder.id),
            confirmed: true,
            ..MediaMoveRequest::default()
        })
        .await
        .unwrap();
    assert_eq!(filed.moved, 2);
    let tree = store.tree().await.unwrap();
    assert_eq!(tree.nodes.iter().find(|n| n.folder_id == Some(folder.id)).unwrap().count, 2);
    assert_eq!(store.detail(ids[0]).await.unwrap().unwrap().category_name, before.category_name);
    assert!(store.delete_folder(inner.id).await.unwrap());
    assert!(store.delete_folder(folder.id).await.unwrap());
    assert!(!store.tree().await.unwrap().nodes.iter().any(|n| n.folder_id == Some(folder.id)));

    // Catégories : créée, secondaire, supprimée ; un code pris est refusé avec le texte du serveur.
    let request = CategoryCreateRequest {
        code: "SOIR".to_owned(),
        name: Some("Soirée".to_owned()),
        ..CategoryCreateRequest::default()
    };
    let evening = store.create_category(&request).await.unwrap();
    assert!(matches!(status(store.create_category(&request).await), 400 | 409));
    assert!(store.has_secondary_categories());
    for remove in [false, true] {
        let membership = MediaCategoryMembershipRequest {
            ids: ids.clone(),
            category_id: evening.id,
            remove,
        };
        store.set_secondary_category(&membership).await.unwrap();
        // Une catégorie portée par des titres ne se supprime pas : le serveur dit pourquoi.
        assert!(remove || status(store.delete_category(evening.id).await) == 409);
    }
    store.delete_category(evening.id).await.unwrap();

    // Fiche : relue, modifiée, historique, hors diffusion puis remise.
    let update = MediaUpdateRequest {
        title: "Titre changé « é »".to_owned(),
        artist: before.artist.clone(),
        year: Some(1987),
        kind: before.kind,
        category_id: before.category_id,
        is_enabled: true,
        start_date: Some(DateTime::utc(2026, 1, 1, 0, 0, 0)),
        ..MediaUpdateRequest::default()
    };
    let updated = store.update(ids[0], &update).await.unwrap();
    assert_eq!((updated.title.as_str(), updated.year), ("Titre changé « é »", Some(1987)));
    store.history(ids[0], 10).await.unwrap().unwrap();
    assert!(store.disable(ids[1]).await.unwrap());
    assert!(!store.detail(ids[1]).await.unwrap().unwrap().is_enabled);
    assert!(store.restore(ids[1]).await.unwrap());
    assert!(store.detail(999_999).await.unwrap().is_none());

    // Envoi d'un fichier en multipart, relu à l'octet près, puis supprimé pour de bon.
    let sent = wav(&tmp, "jingle « été ».wav", 1500);
    let steps = Arc::new(AtomicUsize::new(0));
    let count = steps.clone();
    let progress: Progress<f64> = Arc::new(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
    });
    let length = i64::try_from(fs::metadata(&sent).unwrap().len()).unwrap();
    let request = MediaUploadRequest {
        category_id: jingles,
        file_name: "jingle « été ».wav".to_owned(),
        length,
        title: Some("Jingle d'été".to_owned()),
        ..MediaUploadRequest::default()
    };
    let uploaded = store.upload(Path::new(&sent), &request, Some(&progress)).await.unwrap();
    assert!(uploaded.created && steps.load(Ordering::SeqCst) > 0, "{uploaded:?}");
    api.download_media(uploaded.item.id, &tmp.at("relu.wav")).await.unwrap();
    assert_eq!(fs::read(tmp.at("relu.wav")).unwrap(), fs::read(&sent).unwrap());
    let delete = MediaDeleteRequest {
        ids: vec![uploaded.item.id],
        confirmed: true,
    };
    assert_eq!(store.delete(&delete).await.unwrap().deleted.len(), 1);
    assert!(store.detail(uploaded.item.id).await.unwrap().is_none());

    // Marqueurs : le fichier est rapatrié pour les poser, puis ils sont enregistrés.
    let localizer = Arc::new(MediaLocalizer::new(api.clone(), None, tmp.at("fichiers")));
    let cues = LocalizingCueStore::new(Arc::new(ApiCueStore::new(api.clone())), localizer.clone());
    let sheet = cues.get(ids[0]).await.unwrap().unwrap();
    assert!(Path::new(&sheet.file_path).exists());
    let manual = ManualCuesDto {
        cue_in_ms: Some(120),
        segue_ms: Some(2400),
        no_intro: Some(true),
        ..ManualCuesDto::default()
    };
    let saved = cues.save(ids[0], &manual).await.unwrap();
    assert_eq!((saved.effective.cue_in_ms, saved.effective.segue_ms), (120, Some(2400)));
    let copy = localizer.ensure(ids[1], "/chemin/du/serveur/absent.mp3").await.unwrap();
    assert!(fs::metadata(copy).unwrap().len() > 0);

    // Un animateur lit sans modifier.
    let host = ApiMediaStore::new(login(&server, "julie").await, "RADIO");
    assert_eq!(host.page(&query).await.unwrap().total, 8);
    assert_eq!(status(host.delete_category(jingles).await), 403);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande le serveur C#"]
async fn the_log_is_generated_edited_exported_and_imported_on_a_real_server() {
    let server = Server::one_station();
    let api = login(&server, "regie").await;
    let mut log = ApiLogStore::new(api.clone(), "RADIO");
    log.generation_poll_interval = Duration::from_millis(100);
    let (h1, h2) = (next_hour(3), next_hour(4));

    // Horloges, séquences, listes, grille, exceptions, règles : écrites puis relues.
    let clock = log
        .get_clocks(STATION)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.code == "STD")
        .unwrap();
    let mut slots = clock.slots.clone();
    slots[0].label = Some("Ouverture é".to_owned());
    let same = ClockDto { slots, ..clock.clone() };
    assert_eq!(log.save_clock(&same).await.unwrap().slots[0].label.as_deref(), Some("Ouverture é"));
    let template = MusicTemplateDto {
        station_id: STATION,
        code: "SEQ".to_owned(),
        name: "Séquence d'essai".to_owned(),
        slots: vec![MusicTemplateSlotDto {
            source: clock.slots.iter().find(|s| s.source.category_id.is_some()).unwrap().source.clone(),
            ..MusicTemplateSlotDto::default()
        }],
        ..MusicTemplateDto::default()
    };
    let template = log.save_template(&template).await.unwrap();
    assert!(log.get_templates(STATION).await.unwrap().iter().any(|t| t.id == template.id));
    assert!(log.deletes_templates());
    log.delete_template(STATION, template.id).await.unwrap();
    let list = LogListDto {
        station_id: STATION,
        code: "ECRAN20".to_owned(),
        name: "Écran d'essai".to_owned(),
        insert_offset_min: Some(20),
        sort_order: 5,
        target_ms: Some(60_000),
        ..LogListDto::default()
    };
    let screen = log.save_list(&list).await.unwrap();
    assert!(log.get_lists(STATION).await.unwrap().iter().any(|l| l.id == screen.id));
    let grid = log.get_grid(STATION, 0).await.unwrap();
    assert!(!grid.is_empty());
    log.set_grid(STATION, &grid[..2]).await.unwrap();
    log.copy_day(STATION, 1, 2, 0).await.unwrap();
    let exception = GridExceptionDto {
        date: chrono::NaiveDate::from_ymd_opt(2027, 1, 1).unwrap(),
        hour: Some(8),
        clock_id: clock.id,
        note: Some("Jour de l'an".to_owned()),
        ..GridExceptionDto::default()
    };
    let exception = log.add_exception(STATION, &exception).await.unwrap();
    assert_eq!(log.get_exceptions(STATION, 0).await.unwrap(), std::slice::from_ref(&exception));
    assert!(log.remove_exception(STATION, exception.id).await.unwrap());
    let rules = log.get_rules(STATION).await.unwrap();
    log.save_rules(STATION, &rules).await.unwrap();
    assert_eq!(log.get_rules(STATION).await.unwrap(), rules);
    if let Some(rule) = log.get_category_rules(STATION).await.unwrap().first() {
        log.save_category_rule(rule).await.unwrap();
    }

    // Génération suivie : progression, bilan, dernière génération.
    assert!(log.tracks_generations());
    let request = GenerationRequestDto {
        from_utc: h1,
        to_utc: h2.add_ms(HOUR_MS),
        seed: Some(7),
        ..GenerationRequestDto::default()
    };
    let steps = Arc::new(Mutex::new(0));
    let count = steps.clone();
    let progress: Progress<radio_client_core::generation_tracking::GenerationProgress> = Arc::new(move |_| *count.lock().unwrap() += 1);
    let report = log.run_generation(STATION, &request, Some(&progress)).await.unwrap();
    assert_eq!(report.hours_generated, 4, "deux heures, de la liste principale et de l'écran");
    assert!(*steps.lock().unwrap() > 0);
    assert!(log.current_generation(STATION).await.unwrap().is_some());
    let hours = log.get_hours(STATION, h1, h2.add_ms(HOUR_MS)).await.unwrap();
    assert_eq!(hours.len(), 2);
    let music: Vec<_> = hours[0].entries.iter().filter(|e| e.kind == ItemKind::Music).cloned().collect();
    assert!(music.len() > 3, "{} titres", music.len());

    // Lignes : insérée, déplacée, remplacée, retirée seule puis en groupe.
    let media = music[0].media_item_id.unwrap();
    let hour = log.insert_entry(STATION, h1, 0, media).await.unwrap();
    assert_eq!(hour.entries.len(), hours[0].entries.len() + 1);
    let first = hour.entries[0].clone();
    let hour = log.move_entry(STATION, first.id, 2).await.unwrap();
    assert_eq!(hour.entries.iter().position(|e| e.id == first.id), Some(2));
    log.replace_entry(STATION, music[1].id).await.unwrap();
    let hour = log.remove_entry(STATION, first.id).await.unwrap();
    assert!(!hour.entries.iter().any(|e| e.id == first.id));
    let last: Vec<i64> = hour
        .entries
        .iter()
        .rev()
        .filter(|e| e.kind == ItemKind::Music)
        .take(2)
        .map(|e| e.id)
        .collect();
    let removal = log.remove_entries(STATION, &last).await.unwrap();
    assert_eq!((removal.removed.len(), removal.kept.len()), (2, 0));
    assert!(matches!(status(log.remove_entry(STATION, 999_999).await), 400 | 404));

    // Voix posée sur une ligne, export et import, heure libre, heure régénérée.
    let m3u = log.export_hour(STATION, h1, "m3u", 0).await.unwrap();
    assert!(m3u.starts_with("#EXTM3U"));
    let xml = log.export_hour(STATION, h1, "xml", 0).await.unwrap();
    let imported = log.import_hour(STATION, h2, &m3u, 0).await.unwrap();
    assert!(!imported.entries.is_empty());
    assert_eq!(
        log.import_hour(STATION, h2, &xml, 0).await.unwrap().entries.len(),
        imported.entries.len()
    );
    assert!(log.supports_free_hours());
    log.set_hour_free(STATION, h2, true).await.unwrap();
    log.set_hour_free(STATION, h2, false).await.unwrap();
    assert_eq!(log.regenerate_hour(STATION, h1).await.unwrap().hours_generated, 1);
    log.preview_generation(STATION, h1, h2, 0).await.unwrap();

    // Campagne : créée, bilan, supprimée.
    let campaign = AdCampaignDto {
        station_id: STATION,
        name: "Campagne d'essai".to_owned(),
        media_item_id: media,
        start_date: h1.date(),
        end_date: h1.date(),
        is_active: true,
        ..AdCampaignDto::default()
    };
    let campaign = log.save_campaign(&campaign).await.unwrap();
    assert_eq!(log.get_campaigns(STATION, true).await.unwrap().len(), 1);
    log.campaign_report(STATION, campaign.id, h1, h2).await.unwrap();
    assert!(log.delete_campaign(STATION, campaign.id).await.unwrap());
    assert!(log.delete_list(STATION, screen.id).await.unwrap());

    // L'heure suivante, chargée dans la playlist d'antenne, se recharge avec son aperçu puis sa confirmation.
    let h0 = next_hour(1);
    let request = GenerationRequestDto {
        from_utc: h0,
        to_utc: h0.add_ms(HOUR_MS),
        ..GenerationRequestDto::default()
    };
    log.generate_with(STATION, &request).await.unwrap();
    let link = HttpStationLink::new(api, "RADIO");
    let load = radio_contracts::AirCommandDto {
        kind: "LoadNextHour".to_owned(),
        ..radio_contracts::AirCommandDto::default()
    };
    let loaded = link.command(&load).await.unwrap();
    assert!(loaded.accepted, "{loaded:?}");
    assert_eq!(log.get_hours(STATION, h0, h0.add_ms(HOUR_MS)).await.unwrap()[0].state, 1);
    assert!(log.edits_loaded_hours() && log.regenerates_loaded_hours());
    let preview = log.reload_loaded_hour(STATION, h0, false, None).await.unwrap();
    assert!(!preview.applied);
    log.regenerate_loaded_hour(STATION, h0, false, None).await.unwrap();
}

/// `LiveServerVoiceSlotTests`, sans l'écran.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande le serveur C#"]
async fn voice_slots_are_planned_listed_filled_refilled_cleared_and_locked_on_a_real_server() {
    let server = Server::one_station();
    let tmp = Scratch::new();
    let api = login(&server, "regie").await;
    let log = ApiLogStore::new(api.clone(), "RADIO");
    let voices = ApiVoiceTrackStore::new(api.clone(), "RADIO", "regie");

    // 1. Prévoir un emplacement dans l'horloge ; refusé dans une horloge d'écran.
    let mut clock = log
        .get_clocks(STATION)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.code == "STD")
        .unwrap();
    let slot = |label: Option<&str>, duration_ms| ClockSlotDto {
        kind: ClockSlotKind::VoiceTrack,
        label: label.map(str::to_owned),
        duration_ms,
        ..ClockSlotDto::default()
    };
    clock.slots.insert(2, slot(Some("VT d'essai"), Some(15_000)));
    clock.slots.insert(4, slot(None, None));
    for (i, s) in (0..).zip(&mut clock.slots) {
        s.position = i;
    }
    let saved = log.save_clock(&clock).await.unwrap();
    let planned: Vec<_> = saved
        .slots
        .iter()
        .filter(|s| s.kind == ClockSlotKind::VoiceTrack)
        .map(|s| s.duration_ms)
        .collect();
    assert_eq!(planned, [Some(15_000), None]);
    let screen = LogListDto {
        station_id: STATION,
        code: "VTESSAI".to_owned(),
        name: "Écran d'essai".to_owned(),
        insert_offset_min: Some(15),
        ..LogListDto::default()
    };
    let screen = log.save_list(&screen).await.unwrap();
    let wrong = ClockDto {
        station_id: STATION,
        code: "VTECRAN".to_owned(),
        name: "Écran avec voix".to_owned(),
        slots: vec![slot(None, Some(20_000))],
        log_list_id: screen.id,
        ..ClockDto::default()
    };
    assert_eq!(status(log.save_clock(&wrong).await), 400);

    // 2 et 3. Générer, lister : la voix à enregistrer et son contexte.
    let (h1, h2) = (next_hour(1), next_hour(3));
    for hour in [h1, h2] {
        let request = GenerationRequestDto {
            from_utc: hour,
            to_utc: hour.add_ms(HOUR_MS),
            ..GenerationRequestDto::default()
        };
        assert!(log.generate_with(STATION, &request).await.unwrap().hours_generated > 0);
    }
    let hour_of = async |hour: DateTime| log.get_hours(STATION, hour, hour.add_ms(HOUR_MS)).await.unwrap().remove(0);
    let empty: Vec<_> = hour_of(h2).await.entries.into_iter().filter(|e| e.is_empty_voice_slot()).collect();
    assert_eq!(empty.len(), 2);
    assert_eq!((empty[0].title.as_str(), empty[0].voice_slot_ms), ("VT d'essai", Some(15_000)));
    let scheduled = async || {
        let schedule = log.get_voice_track_schedule(STATION, h2.date(), 2).await.unwrap();
        schedule
            .days
            .into_iter()
            .flat_map(|d| d.hours)
            .find(|h| h.hour_start_utc == h2)
            .unwrap()
    };
    let hour = scheduled().await;
    assert_eq!((hour.editable, hour.to_record, hour.to_record_ms), (true, 2, 35_000));
    let item = hour.items.iter().find(|i| i.log_entry_id == empty[0].id).unwrap().clone();
    assert_eq!(item.state, VoiceTrackScheduleState::ToRecord);
    let previous = item.previous.unwrap();

    // 4 et 5. Remplir en un appel, puis réenregistrer : le précédent est révisé depuis ses marqueurs d'origine.
    let revised = |segue: i32| CuePointsDto {
        segue_ms: Some(segue),
        ..previous.cues.clone()
    };
    let placed = voices
        .commit_to_slot(STATION, &mut take(&tmp, "prise-1.wav", 1200, Some(revised(2000))), empty[0].id)
        .await
        .unwrap();
    let line = |hour: &radio_contracts::LogHourDto, id: i64| hour.entries.iter().find(|e| e.id == id).unwrap().clone();
    let filled = placed.hour.unwrap();
    assert_eq!(line(&filled, empty[0].id).media_item_id, Some(placed.track.media_item_id));
    assert_eq!(line(&filled, previous.log_entry_id).cues.segue_ms, Some(2000));
    let recorded = scheduled().await;
    let recorded = recorded.items.iter().find(|i| i.log_entry_id == empty[0].id).unwrap();
    assert_eq!(recorded.state, VoiceTrackScheduleState::Recorded);
    assert_eq!(recorded.recorded_by.as_deref(), Some("regie"));
    let retake = voices
        .commit_to_slot(STATION, &mut take(&tmp, "prise-2.wav", 1000, Some(revised(1500))), empty[0].id)
        .await
        .unwrap();
    assert_ne!(retake.track.media_item_id, placed.track.media_item_id);

    // 6 et 7. Remplir en deux temps, puis vider.
    let overlay = VoiceOverlayDto {
        file_path: wav(&tmp, "dépôt.wav", 900),
        title: "VT déposé".to_owned(),
        duration_ms: 900,
        cue_out_ms: 900,
        ..VoiceOverlayDto::default()
    };
    let deposited = voices.commit_overlay(STATION, &overlay).await.unwrap();
    let fill = VoiceSlotFillRequest {
        media_item_id: deposited.media_item_id.unwrap(),
        duck: Some(VoiceDuckDto {
            duck_db: -12.0,
            down_ms: 400,
            up_ms: 800,
        }),
        ..VoiceSlotFillRequest::default()
    };
    let two = log.fill_voice_slot(STATION, empty[1].id, &fill).await.unwrap();
    assert_eq!(line(&two, empty[1].id).media_item_id, deposited.media_item_id);
    let cleared = log.clear_voice_slot(STATION, empty[0].id).await.unwrap();
    assert!(line(&cleared, empty[0].id).is_empty_voice_slot());
    assert_eq!(line(&cleared, previous.log_entry_id).cues.segue_ms, previous.cues.segue_ms);

    // Une voix posée pendant une ligne, une voix rangée après une autre.
    let music = cleared.entries.iter().find(|e| e.kind == ItemKind::Music).unwrap().id;
    let laid = log.set_overlay(STATION, music, Some(&deposited)).await.unwrap();
    assert!(line(&laid, music).overlay.is_some());
    assert!(line(&log.set_overlay(STATION, music, None).await.unwrap(), music).overlay.is_none());
    let after = voices
        .commit_to_log(STATION, &mut take(&tmp, "après.wav", 800, None), Some(music), None)
        .await
        .unwrap();
    assert_eq!(after.hour.unwrap().entries.len(), cleared.entries.len() + 1);

    // 8. Droits : l'animateur remplit et vide, mais ne touche pas aux horloges.
    let host = login(&server, "julie").await;
    let host_log = ApiLogStore::new(host.clone(), "RADIO");
    ApiVoiceTrackStore::new(host, "RADIO", "julie")
        .commit_to_slot(STATION, &mut take(&tmp, "prise-hôte.wav", 700, None), empty[0].id)
        .await
        .unwrap();
    host_log.clear_voice_slot(STATION, empty[0].id).await.unwrap();
    assert_eq!(status(host_log.save_clock(&saved).await), 403);

    // 9 et 10. Heure chargée dans la playlist : 409 ; ligne ordinaire : 400.
    let load = radio_contracts::AirCommandDto {
        kind: "LoadNextHour".to_owned(),
        ..radio_contracts::AirCommandDto::default()
    };
    HttpStationLink::new(api, "RADIO").command(&load).await.unwrap();
    let loaded = hour_of(h1).await;
    assert_eq!(loaded.state, 1);
    let locked = loaded.entries.iter().find(|e| e.is_voice_slot()).unwrap().id;
    let mut refused = take(&tmp, "refusée.wav", 700, None);
    assert_eq!(status(voices.commit_to_slot(STATION, &mut refused, locked).await), 409);
    assert_eq!(status(log.clear_voice_slot(STATION, locked).await), 409);
    assert_eq!(status(log.clear_voice_slot(STATION, music).await), 400);
}
