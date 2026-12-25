//! Porte de `MediaCueServiceTests.cs` (les regles de reperes ont leurs tests dans `radio-contracts`).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use radio_audio::analysis::{AudioAnalyzer, CueDetectorOptions};
use radio_audio::decoding::{AudioDecoder, AudioDecoderFactory};
use radio_audio::{AudioError, AudioFormat, TimeSpan};
use radio_automation::air_time;
use radio_contracts::{DateTime, ItemKind, ManualCuesDto, MediaSearchRequest};
use radio_server_core::MediaCueService;
use radio_server_data::{MediaItem, media_search};

use super::shelf::Shelf;
use crate::common::{TempDir, invalid, sql};

async fn houdini() -> (Shelf, i64) {
    let shelf = Shelf::new().await;
    let id = shelf
        .add_item(MediaItem {
            duration_ms: 185_000,
            auto_cue_in_ms: Some(120),
            auto_cue_out_ms: Some(184_500),
            auto_segue_ms: Some(181_000),
            auto_outro_start_ms: Some(179_000),
            replay_gain_db: Some(-3.5),
            loudness_lufs: Some(-14.5),
            waveform_peaks: Some(vec![0, 10, 200, 255, 30]),
            waveform_ms_per_column: 20,
            analyzed_at: Some(DateTime::utc_now()),
            ..shelf.item("Houdini", None, ItemKind::Music)
        })
        .await;
    (shelf, id)
}

fn service(shelf: &Shelf) -> MediaCueService {
    MediaCueService::new(shelf.db(), None)
}

/// Rien de manuel ; « aucun » : faux (contrat 1.37).
fn nothing() -> ManualCuesDto {
    none_flags(false, false, false)
}

fn none_flags(intro: bool, outro: bool, segue: bool) -> ManualCuesDto {
    ManualCuesDto {
        no_intro: Some(intro),
        no_outro: Some(outro),
        no_segue: Some(segue),
        ..Default::default()
    }
}

fn near(got: f32, expected: f32) {
    assert!((got - expected).abs() < 1e-4, "{got} au lieu de {expected}");
}

#[tokio::test]
async fn get_returns_auto_manual_effective_and_waveform() {
    let (shelf, id) = houdini().await;
    let service = service(&shelf);
    let dto = service.get(id).await.unwrap().unwrap();
    assert_eq!(dto.auto.cue_in_ms, 120);
    assert_eq!(dto.auto.segue_ms, Some(181_000));
    assert_eq!(dto.manual, nothing());
    assert_eq!(dto.effective.cue_in_ms, 120);
    near(dto.effective.gain_db, -3.5);
    let waveform = dto.waveform.unwrap();
    assert_eq!(waveform.peaks.len(), 5);
    assert_eq!(waveform.ms_per_column, 20);
    assert_eq!(dto.loudness_lufs, Some(-14.5));
    assert_eq!(service.waveform(id).await.unwrap().unwrap().peaks[3], 255);
    assert!(service.get(9999).await.unwrap().is_none());
}

#[tokio::test]
async fn save_overrides_only_the_given_markers_and_null_reverts_to_auto() {
    let (shelf, id) = houdini().await;
    let service = service(&shelf);
    let manual = ManualCuesDto {
        cue_in_ms: Some(0),
        segue_ms: Some(175_000),
        intro_end_ms: Some(12_000),
        gain_override_db: Some(-1.0),
        ..Default::default()
    };
    let saved = service.save(id, &manual).await.unwrap().effective;
    assert_eq!(saved.cue_in_ms, 0);
    assert_eq!(saved.segue_ms, Some(175_000));
    assert_eq!(saved.intro_end_ms, Some(12_000));
    assert_eq!(saved.outro_start_ms, Some(179_000), "pas de surcharge : valeur automatique");
    near(saved.gain_db, -1.0);

    let row = shelf.read(id).await;
    assert_eq!((row.cue_in_ms, row.segue_ms), (Some(0), Some(175_000)));
    assert_eq!(row.auto_segue_ms, Some(181_000), "l'automatique n'est jamais ecrase");
    let effective = row.effective_cues();
    assert_eq!(effective.segue_ms, Some(175_000), "l'automation lit les memes valeurs effectives");

    let reverted = service.save(id, &ManualCuesDto::empty()).await.unwrap();
    assert_eq!(reverted.effective.segue_ms, Some(181_000));
    assert_eq!(reverted.effective.cue_in_ms, 120);
    assert_eq!(reverted.manual, nothing());
}

#[tokio::test]
async fn save_rejects_inconsistent_markers_and_leaves_the_row_untouched() {
    let (shelf, id) = houdini().await;
    let service = service(&shelf);
    let crossed = ManualCuesDto {
        cue_in_ms: Some(100_000),
        cue_out_ms: Some(90_000),
        ..Default::default()
    };
    assert!(invalid(service.save(id, &crossed).await).contains("cue-out"));
    let late = ManualCuesDto {
        segue_ms: Some(190_000),
        ..Default::default()
    };
    assert!(invalid(service.save(id, &late).await).contains("segue"));
    let loud = ManualCuesDto {
        gain_override_db: Some(40.0),
        ..Default::default()
    };
    assert!(invalid(service.save(id, &loud).await).contains("gain"));
    assert_eq!(shelf.read(id).await.cue_in_ms, None);
}

#[tokio::test]
async fn extended_markers_round_trip_and_hook_falls_back_to_the_detected_one() {
    let (shelf, id) = houdini().await;
    sql(
        shelf.db(),
        "UPDATE `MediaItems` SET `AutoHookInMs` = 60000, `AutoHookOutMs` = 70000",
    )
    .await;
    let service = service(&shelf);
    let dto = service.get(id).await.unwrap().unwrap();
    assert_eq!(dto.auto.hook_in_ms, Some(60_000));
    assert_eq!(dto.effective.hook_out_ms, Some(70_000));
    assert_eq!(dto.effective.hook_fade_ms, Some(1500), "fondu par defaut du hook detecte");
    assert_eq!(dto.effective.anchor_ms, None);

    let manual = ManualCuesDto {
        intro_end_ms: Some(8000),
        intro2_ms: Some(12_000),
        intro3_ms: Some(15_000),
        hook_in_ms: Some(90_000),
        hook_out_ms: Some(98_000),
        hook_fade_ms: Some(800),
        loop_in_ms: Some(30_000),
        loop_out_ms: Some(38_000),
        anchor_ms: Some(2000),
        ..Default::default()
    };
    let saved = service.save(id, &manual).await.unwrap().effective;
    assert_eq!((saved.intro2_ms, saved.intro3_ms), (Some(12_000), Some(15_000)));
    assert_eq!((saved.hook_in_ms, saved.hook_fade_ms), (Some(90_000), Some(800)));
    assert_eq!((saved.loop_out_ms, saved.anchor_ms), (Some(38_000), Some(2000)));
    let row = shelf.read(id).await;
    assert_eq!(row.auto_hook_in_ms, Some(60_000), "la detection n'est jamais ecrasee");
    let effective = row.effective_cues();
    assert_eq!(effective.hook_in_ms, Some(90_000), "l'automation lit la surcharge");
    assert_eq!(effective.intro3_ms, Some(15_000));

    let early = ManualCuesDto {
        anchor_ms: Some(10),
        ..Default::default()
    };
    assert!(invalid(service.save(id, &early).await).contains("ancre"));
    let reverted = service.save(id, &ManualCuesDto::empty()).await.unwrap().effective;
    assert_eq!(reverted.hook_in_ms, Some(60_000), "retour au hook detecte");
    assert_eq!(reverted.loop_in_ms, None);
}

#[tokio::test]
async fn get_analyzes_on_demand_when_the_waveform_is_missing_and_the_file_exists() {
    let shelf = Shelf::new().await;
    let folder = TempDir::new("cue-ondemand");
    let present = folder.write("present.wav", [0; 64]);
    let imported = MediaItem {
        cue_out_ms: Some(179_000),
        segue_ms: Some(175_000),
        auto_cue_out_ms: None,
        file_path: present.to_str().unwrap().into(),
        ..shelf.item("Import mAirList", None, ItemKind::Music)
    };
    let with_file = shelf.add_item(imported).await;
    let without_file = shelf.add("absent", None, ItemKind::Music).await;
    let decoders = Arc::new(ToneDecoders::default());
    let opened = || decoders.0.load(Ordering::SeqCst);
    let analyzer = AudioAnalyzer::with_options(decoders.clone(), AudioFormat::new(8000, 2), CueDetectorOptions::default());
    let service = MediaCueService::new(shelf.db(), Some(Arc::new(analyzer)));

    let dto = service.get(with_file).await.unwrap().unwrap();
    let waveform = dto.waveform.expect("analyse a la demande a la premiere ouverture");
    assert!(!waveform.peaks.is_empty());
    let segue = dto.effective.segue_ms;
    assert_eq!(segue, Some(175_000), "les marqueurs manuels importes restent prioritaires");
    assert_eq!(opened(), 1);
    assert!(!service.waveform(with_file).await.unwrap().unwrap().peaks.is_empty());
    assert_eq!(opened(), 1, "une seule analyse : le resultat est en base");
    assert!(shelf.read(with_file).await.analyzed_at.is_some());

    let absent = service.get(without_file).await.unwrap().unwrap();
    assert!(absent.waveform.is_none(), "fichier absent : pas d'analyse possible");
    let absent = MediaCueService::new(shelf.db(), None).get(without_file).await.unwrap().unwrap();
    assert!(absent.waveform.is_none(), "sans analyseur : seulement ce que le scan a calcule");
    assert_eq!(opened(), 1);
}

// ------------------------------------------------------------------ marqueur « aucun » (contrat 1.37)

#[tokio::test]
async fn none_removes_outro_and_segue_even_when_the_analysis_found_them() {
    let (shelf, id) = houdini().await;
    let service = service(&shelf);
    let saved = service.save(id, &none_flags(false, true, true)).await.unwrap();
    assert_eq!(saved.effective.outro_start_ms, None, "« aucun » l'emporte sur l'analyse");
    assert_eq!(saved.effective.segue_ms, None);
    // L'analyse reste connue : « Revenir à l'automatique » la retrouve.
    assert_eq!((saved.auto.outro_start_ms, saved.auto.segue_ms), (Some(179_000), Some(181_000)));
    assert_eq!(
        saved.manual,
        none_flags(false, true, true),
        "un serveur 1.37 dit toujours vrai ou faux"
    );

    let row = shelf.read(id).await;
    assert!(row.no_outro && row.no_segue);
    assert_eq!(row.outro_start_ms, None);
    assert_eq!(row.auto_outro_start_ms, Some(179_000), "l'automatique n'est jamais ecrase");
    let effective = row.effective_cues();
    assert_eq!((effective.outro_start_ms, effective.segue_ms), (None, None));
    assert_eq!(media_search::to_dto(&row).cues.segue_ms, None, "la mediatheque aussi");
    let line = air_time::line_ms(ItemKind::Music, None, &effective, row.duration_ms);
    assert_eq!(line, 184_500 - 120, "sans enchainement, le titre passe jusqu'a sa fin");

    // Page de la mediatheque (projection sans la forme d'onde) : memes valeurs effectives.
    let request = MediaSearchRequest {
        station_id: shelf.station,
        ..Default::default()
    };
    let page = shelf.library().search(&request).await.unwrap();
    let listed = &page.items.iter().find(|i| i.id == id).unwrap().cues;
    assert_eq!((listed.segue_ms, listed.outro_start_ms), (None, None));

    let reread = service.get(id).await.unwrap().unwrap();
    assert_eq!(reread.effective.segue_ms, None);
    assert_eq!(reread.manual.no_segue, Some(true));

    let back = service.save(id, &nothing()).await.unwrap().effective;
    assert_eq!(back.outro_start_ms, Some(179_000), "faux : retour a l'automatique");
    assert_eq!(back.segue_ms, Some(181_000));
}

#[tokio::test]
async fn an_older_client_that_sends_no_flag_keeps_none_and_a_manual_value_wins() {
    let (shelf, id) = houdini().await;
    let service = service(&shelf);
    service.save(id, &none_flags(true, true, true)).await.unwrap();

    // Poste de moins de 1.37 : il ne connait pas les drapeaux (null) et enregistre un autre marqueur.
    let older = ManualCuesDto {
        cue_in_ms: Some(500),
        ..Default::default()
    };
    let older = service.save(id, &older).await.unwrap();
    assert_eq!(older.effective.cue_in_ms, 500);
    assert_eq!(
        older.effective.outro_start_ms, None,
        "un poste plus ancien n'efface pas « aucun » sans le savoir"
    );
    assert_eq!(older.effective.segue_ms, None);
    assert_eq!(older.manual.no_intro, Some(true));

    // Une valeur posee a la main l'emporte et efface le drapeau, quel que soit le poste.
    let placed = ManualCuesDto {
        outro_start_ms: Some(170_000),
        no_outro: Some(true),
        ..Default::default()
    };
    let placed = service.save(id, &placed).await.unwrap();
    assert_eq!(placed.effective.outro_start_ms, Some(170_000));
    assert_eq!(placed.manual.no_outro, Some(false), "la valeur manuelle remplace « aucun »");
    assert_eq!(placed.effective.segue_ms, None, "les autres drapeaux ne bougent pas");
    assert!(!shelf.read(id).await.no_outro);
}

#[tokio::test]
async fn a_new_analysis_refreshes_the_automatic_values_but_keeps_none() {
    let (shelf, id) = houdini().await;
    let service = service(&shelf);
    service.save(id, &none_flags(false, true, true)).await.unwrap();
    // Ce que ferait le scan.
    sql(
        shelf.db(),
        "UPDATE `MediaItems` SET `AutoSegueMs` = 182000, `AutoOutroStartMs` = 178000",
    )
    .await;
    let dto = service.get(id).await.unwrap().unwrap();
    assert_eq!(dto.auto.segue_ms, Some(182_000));
    assert_eq!(
        dto.effective.segue_ms, None,
        "le choix de l'operateur survit a une nouvelle analyse"
    );
    assert_eq!(dto.effective.outro_start_ms, None);
}

#[tokio::test]
async fn an_older_sqlite_database_receives_the_columns_and_its_markers_stay_automatic() {
    let (shelf, id) = houdini().await;
    let service = service(&shelf);
    for column in ["NoIntro", "NoOutro", "NoSegue"] {
        sql(shelf.db(), &format!("ALTER TABLE MediaItems DROP COLUMN {column}")).await;
    }
    assert!(service.get(id).await.is_err());
    shelf.db().initialize_schema().await.unwrap();
    shelf.db().initialize_schema().await.unwrap(); // idempotent
    let dto = service.get(id).await.unwrap().unwrap();
    assert_eq!(
        dto.effective.segue_ms,
        Some(181_000),
        "un element d'avant la colonne reste automatique"
    );
    let saved = service.save(id, &none_flags(false, false, true)).await.unwrap();
    assert_eq!(saved.effective.segue_ms, None);
}

/// Decodeur synthetique : 2 s de sinusoide, quel que soit le fichier.
#[derive(Default)]
struct ToneDecoders(AtomicU32);

struct Tone(AudioFormat, usize);

impl AudioDecoderFactory for ToneDecoders {
    fn open(&self, _: &str, target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Tone(target, target.sample_rate as usize * 2)))
    }

    fn supports(&self, _: &str) -> bool {
        true
    }
}

impl AudioDecoder for Tone {
    fn format(&self) -> AudioFormat {
        self.0
    }

    fn total_duration(&self) -> Option<TimeSpan> {
        Some(TimeSpan::from_secs(2))
    }

    fn seek(&mut self, _: TimeSpan) -> Result<(), AudioError> {
        Ok(())
    }

    fn read(&mut self, interleaved: &mut [f32], frames: usize) -> Result<usize, AudioError> {
        let n = frames.min(self.1);
        for (i, sample) in interleaved.iter_mut().take(n * self.0.channels).enumerate() {
            *sample = 0.5 * (i as f32 * 0.05).sin();
        }
        self.1 -= n;
        Ok(n)
    }
}
