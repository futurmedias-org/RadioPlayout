//! Ce que le poste garde sur son disque : voice tracks déposés, piges de démonstration, pics d'un WAV, cache des médias, historique de diffusion hors ligne.

use std::fs::{self, FileTimes};
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use chrono::{Days, NaiveDate};
use radio_audio::AudioFormat;
use radio_audio::analysis::WaveformBuilder;
use radio_audio::recording::{WavSampleFormat, WavWriter};
use radio_automation::PlaylistEntry;
use radio_automation::voice_tracking::{VoiceTrackPlanResult, VoiceTrackTimeline};
use radio_client_core::Error;
use radio_client_core::aircheck_store::AircheckStore;
use radio_client_core::demo_aircheck_store::{DemoAircheckStore, HOUR_BYTES};
use radio_client_core::local_media_cache::LocalMediaCache;
use radio_client_core::offline_as_run_queue::OfflineAsRunQueue;
use radio_client_core::voice_track_store::{LocalVoiceTrackStore, VoiceTrackStore};
use radio_client_core::wav_peak_reader;
use radio_contracts::{CuePointsDto, ItemKind};

use super::golden_files::as_run;
use super::scratch::Scratch;

// ------------------------------------------------------------------ voice tracks

fn plan(file: &Path, next_offset_ms: Option<i32>, with_previous: bool, warnings: &[&str]) -> VoiceTrackPlanResult {
    VoiceTrackPlanResult {
        voice_track: PlaylistEntry {
            kind: ItemKind::Voicetrack,
            title: "Voice track".to_owned(),
            file_path: file.to_string_lossy().into_owned(),
            duration_ms: 3000,
            ..PlaylistEntry::default()
        },
        previous_cues: with_previous.then(|| CuePointsDto {
            segue_ms: Some(170_000),
            ..CuePointsDto::default()
        }),
        timeline: VoiceTrackTimeline {
            previous_position_at_record_start_ms: None,
            next_start_offset_in_recording_ms: next_offset_ms,
            recording_duration_ms: 3000,
        },
        warnings: warnings.iter().map(|w| (*w).to_owned()).collect(),
    }
}

#[tokio::test]
async fn local_store_copies_the_wav_journals_the_plan_and_returns_increasing_ids() {
    let tmp = Scratch::new();
    let take = tmp.write("prise.tmp", b"");
    let store = LocalVoiceTrackStore::new(tmp.dir()).unwrap();
    let mut first = plan(&take, Some(1500), true, &["test"]);
    assert_eq!(store.commit(3, 11, &mut first).await.unwrap(), 1);
    assert_eq!(store.commit(3, 11, &mut plan(&take, None, true, &[])).await.unwrap(), 2);
    let kept = Path::new(&first.voice_track.file_path);
    assert!(kept != take && kept.starts_with(store.directory()) && kept.is_file());
    assert_eq!(kept.extension().unwrap(), "wav");
    let wavs = fs::read_dir(store.directory())
        .unwrap()
        .filter(|f| f.as_ref().unwrap().path().extension().unwrap() == "wav");
    assert_eq!(wavs.count(), 2, "deux validations la même seconde ne s'écrasent pas");
    let journal = store.read_all().unwrap();
    assert_eq!(journal.len(), 2);
    assert_eq!((journal[0].previous_entry_id, journal[0].station_id), (11, 3));
    assert_eq!(journal[0].timeline.next_start_offset_in_recording_ms, Some(1500));
    assert_eq!(journal[0].warnings, ["test"]);
    assert_eq!(journal[0].previous_cues.as_ref().unwrap().segue_ms, Some(170_000));

    let again = LocalVoiceTrackStore::new(tmp.dir()).unwrap();
    let third = again.commit(3, 11, &mut plan(&take, None, true, &[])).await.unwrap();
    assert_eq!(third, 3, "les identifiants reprennent après le journal existant");

    // Voix « avant B » : pas de marqueurs de précédent dans le journal.
    store.commit(3, 10, &mut plan(&take, Some(500), false, &[])).await.unwrap();
    assert_eq!(store.read_all().unwrap().last().unwrap().previous_cues, None);
    let missing = store.commit(3, 11, &mut plan(&tmp.at("absent.wav"), None, true, &[])).await;
    assert!(matches!(missing, Err(Error::FileNotFound(_))));
}

/// Défaut du C# corrigé : après une coupure pendant l'écriture, la ligne suivante se collait à la ligne tronquée et les deux étaient perdues à la relecture.
#[tokio::test]
async fn a_line_cut_by_a_power_failure_does_not_take_the_next_one_with_it() {
    let tmp = Scratch::new();
    let take = tmp.write("prise.tmp", b"");
    let store = LocalVoiceTrackStore::new(tmp.dir()).unwrap();
    store.commit(3, 11, &mut plan(&take, None, true, &[])).await.unwrap();
    let whole = fs::read(store.journal_path()).unwrap();
    fs::write(store.journal_path(), &whole[..whole.len() / 2]).unwrap();
    store.commit(3, 12, &mut plan(&take, None, true, &[])).await.unwrap();
    let journal = store.read_all().unwrap();
    assert_eq!(journal.iter().map(|e| e.previous_entry_id).collect::<Vec<_>>(), [12]);
}

#[test]
fn an_as_run_line_cut_by_a_power_failure_does_not_take_the_next_one_with_it() {
    let tmp = Scratch::new();
    let file = tmp.at("asrun.jsonl");
    let queue = OfflineAsRunQueue::new(&file).unwrap();
    queue.enqueue(&as_run("a")).unwrap();
    queue.enqueue(&as_run("b")).unwrap();
    let whole = fs::read(&file).unwrap();
    fs::write(&file, &whole[..whole.len() - 10]).unwrap();
    queue.enqueue(&as_run("c")).unwrap();
    let keys: Vec<String> = queue.pending().unwrap().into_iter().map(|a| a.client_key).collect();
    assert_eq!(keys, ["a", "c"], "« b », tronquée, est la seule perdue");
    queue.ack(&["a"]).unwrap();
    assert_eq!(queue.count(), 1);
}

// ------------------------------------------------------------------ pics d'un WAV

#[test]
fn wav_peak_reader_rebuilds_base_format_peaks_from_a_take() {
    let tmp = Scratch::new();
    for format in [WavSampleFormat::Pcm16, WavSampleFormat::Pcm24, WavSampleFormat::Float32] {
        let path = tmp.at("prise.wav");
        // 0,5 s de silence, 1 s de sinus à 0,5, 0,5 s de silence : 100 colonnes de 20 ms.
        let block: Vec<f32> = (0..16_000)
            .map(|i| {
                if (4000..12_000).contains(&i) {
                    0.5 * (i as f32 * 0.3).sin()
                } else {
                    0.0
                }
            })
            .collect();
        let mut writer = WavWriter::create(&path, AudioFormat::new(8000, 1), format).unwrap();
        writer.write(&block, block.len()).unwrap();
        writer.close().unwrap();

        let wave = wav_peak_reader::try_read(&path, 20).unwrap();
        assert_eq!((wave.ms_per_column, wave.duration_ms, wave.peaks.len()), (20, 2000, 100));
        assert!(wave.peaks[..24].iter().all(|p| *p == 0), "silence de tête");
        let loud = WaveformBuilder::encode(0.45)..=WaveformBuilder::encode(0.5);
        assert!(
            wave.peaks[26..74].iter().all(|p| loud.contains(p)),
            "crête du sinus dans chaque colonne"
        );
        assert!(wave.peaks[76..].iter().all(|p| *p == 0), "silence de fin");
    }
    assert!(wav_peak_reader::try_read(&tmp.at("absent.wav"), 20).is_none());
    let garbage: Vec<u8> = (1..=13).collect();
    assert!(
        wav_peak_reader::read(&mut Cursor::new(garbage), 20).unwrap().is_none(),
        "un flux qui n'est pas un WAV n'est pas une erreur"
    );
}

/// Défaut du C# corrigé : un bloc « fmt » trop court ou à la taille absurde levait une exception (ou réservait des gigaoctets) dans l'éditeur au lieu de rendre « pas de pics ».
#[test]
fn a_damaged_wav_header_is_not_a_wave() {
    let wav = |size: u32, body: &[u8]| [b"RIFF\0\0\0\0WAVEfmt ".as_slice(), &size.to_le_bytes(), body].concat();
    for damaged in [wav(8, &[1; 8]), wav(u32::MAX, &[1; 16]), wav(0, b"")] {
        assert!(wav_peak_reader::read(&mut Cursor::new(damaged), 20).unwrap().is_none());
    }
}

// ------------------------------------------------------------------ piges de démonstration

#[tokio::test]
async fn demo_store_offers_plausible_days_refuses_the_current_hour_and_writes_a_small_silent_mp3() {
    let tmp = Scratch::new();
    let today = NaiveDate::from_ymd_opt(2026, 9, 24).unwrap();
    let now = today.and_hms_opt(10, 30, 0).unwrap();
    let mut store = DemoAircheckStore::new("DEMO", move || now);
    store.step_delay = Duration::ZERO;
    let ago = |days| today - Days::new(days);
    let days = store.list(ago(30), today).await.unwrap();
    assert_eq!(days.len(), 6);
    assert_eq!(days[0].local_date, today);
    assert_eq!(
        days[0].hours.iter().map(|h| h.hour).collect::<Vec<_>>(),
        (0..11).collect::<Vec<_>>()
    );
    let current = days[0].hours.last().unwrap();
    assert!(current.is_recording && current.size_bytes < HOUR_BYTES);
    assert_eq!(days[1].hours.len(), 24);
    assert!(
        days[1].hours.iter().all(|h| h.is_complete && h.size_bytes > 57_000_000),
        "une heure à 128 kb/s pèse 57,6 Mo"
    );
    let incomplete = days[2].hours.iter().find(|h| h.hour == 14).unwrap();
    assert!(!incomplete.is_complete, "une heure incomplète pour montrer l'état");
    assert!(!days[3].hours.iter().any(|h| [3, 4].contains(&h.hour)), "un trou : serveur relancé");
    assert_eq!(days[0].hours[0].file_name, "DEMO_2026-09-24_00h.mp3");

    let target = tmp.at("demo.mp3");
    let progress = Arc::new(Mutex::new(Vec::new()));
    let seen = progress.clone();
    let report: radio_client_core::runtime::Progress<f64> = Arc::new(move |p| seen.lock().unwrap().push(p));
    store.download(ago(1), 12, &target, Some(&report)).await.unwrap();
    let bytes = fs::read(&target).unwrap();
    assert!((8_001..200_000).contains(&bytes.len()), "un petit fichier : {}", bytes.len());
    assert_eq!(bytes[..2], [0xFF, 0xFB], "trame MPEG-1 Layer III");
    assert!(progress.lock().unwrap().contains(&1.0));
    assert!(!tmp.at("demo.mp3.part").exists());

    let refused = store.download(today, 10, &tmp.at("x.mp3"), None).await.unwrap_err();
    assert!(refused.to_string().contains("en cours"), "{refused}");
    assert!(matches!(
        store.download(ago(3), 3, &tmp.at("y.mp3"), None).await,
        Err(Error::FileNotFound(_))
    ));

    let settings = store.settings().await.unwrap();
    assert_eq!((settings.retention_days, settings.bitrate_kbps), (30, 128));
    assert_eq!(settings.files_kept as usize, days.iter().map(|d| d.hours.len()).sum::<usize>());
    assert_eq!(settings.used_bytes, days.iter().map(|d| d.total_bytes()).sum::<i64>());
    assert_eq!(store.save_settings(3, None).await.unwrap().retention_days, 3);
    assert_eq!(
        store.list(ago(30), today).await.unwrap().len(),
        3,
        "la démonstration purge comme le serveur"
    );
    assert!(store.save_settings(400, None).await.is_err());
    let saved = store.save_settings(3, Some(192)).await.unwrap();
    assert_eq!((saved.bitrate_kbps, saved.retention_days), (192, 3));
    assert_eq!(
        store.save_settings(3, None).await.unwrap().bitrate_kbps,
        192,
        "qualité non fournie = inchangée"
    );
    assert!(store.save_settings(3, Some(100)).await.is_err());
    assert_eq!(store.bitrate_kbps(), 192, "un refus ne change rien");
}

// ------------------------------------------------------------------ cache des médias

fn dated(path: &Path, seconds_ago: u64) {
    let when = SystemTime::now() - Duration::from_secs(seconds_ago);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_times(FileTimes::new().set_modified(when).set_accessed(when)).unwrap();
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[tokio::test]
async fn the_cache_copies_serves_and_refreshes_a_file() {
    let tmp = Scratch::new();
    let source = tmp.write("Titre.MP3", b"un");
    dated(&source, 60);
    let cache = LocalMediaCache::new(tmp.at("cache"), 1000).unwrap();
    assert!(!cache.is_cached(&text(&source)));
    let local = cache.ensure(&text(&source)).await.unwrap();
    assert_eq!(fs::read(&local).unwrap(), b"un");
    assert!(cache.is_cached(&text(&source)));
    assert_eq!((cache.count(), cache.current_bytes()), (1, 2));
    // Fichier changé sur le partage : recopié ; partage injoignable : le cache sert.
    tmp.write("Titre.MP3", b"deux");
    assert_eq!(fs::read(cache.ensure(&text(&source)).await.unwrap()).unwrap(), b"deux");
    fs::remove_file(&source).unwrap();
    assert_eq!(cache.ensure(&text(&source)).await.unwrap(), local);
    assert!(cache.ensure(&text(&tmp.at("absent.mp3"))).await.is_err());
    assert_eq!(cache.prefetch([text(&source), text(&tmp.at("absent.mp3"))], 5).await, 1);
}

/// Défaut du C# corrigé : un fichier plus grand que le plafond était effacé juste après sa copie, et le chemin rendu au lecteur n'existait plus.
#[tokio::test]
async fn a_file_larger_than_the_cap_is_not_evicted_as_soon_as_it_is_copied() {
    let tmp = Scratch::new();
    let cache = LocalMediaCache::new(tmp.at("cache"), 10).unwrap();
    let small = cache.ensure(&text(&tmp.write("petit.mp3", [1u8; 8]))).await.unwrap();
    dated(&small, 60);
    let big = cache.ensure(&text(&tmp.write("grand.mp3", [2u8; 50]))).await.unwrap();
    assert!(big.exists(), "le chemin rendu à l'appelant existe");
    assert!(!small.exists(), "le moins récent est parti");
}

/// Défaut du C# corrigé : la première demande annulée faisait échouer toutes celles qui attendaient la même copie.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_first_request_does_not_fail_the_others_waiting_for_the_same_copy() {
    let tmp = Scratch::new();
    let source = text(&tmp.write("long.wav", vec![7u8; 60 << 20]));
    let cache = Arc::new(LocalMediaCache::new(tmp.at("cache"), i64::MAX).unwrap());
    let ask = || {
        let (cache, source) = (cache.clone(), source.clone());
        tokio::spawn(async move { cache.ensure(&source).await })
    };
    let first = ask();
    let second = ask();
    tokio::time::sleep(Duration::from_millis(5)).await;
    first.abort();
    let local = second.await.unwrap().unwrap();
    assert_eq!(fs::metadata(local).unwrap().len(), 60 << 20);
}
