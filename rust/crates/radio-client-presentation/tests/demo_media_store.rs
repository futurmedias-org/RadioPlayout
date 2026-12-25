//! Mediatheque, marqueurs et ondes de demonstration.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::TimeSpan;
use radio_client_core::cue_store::{CueAudition, CueStore};
use radio_client_core::media_store::MediaStore;
use radio_client_core::{Error, Progress, block_on};
use radio_client_presentation::services::demo_cue_store::{DemoCueStore, NoAudition, synthesize_peaks};
use radio_client_presentation::services::demo_media_cue_store::DemoMediaCueStore;
use radio_client_presentation::services::demo_media_store::{DemoMediaStore, estimate_duration_ms, guess_tags};
use radio_contracts::*;

/// Dossier temporaire, efface a la fin.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("radio-demo-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    /// Un WAV minimal lisible : 8 kHz mono 16 bits, silence.
    fn wav(&self, name: &str, milliseconds: u32) -> PathBuf {
        let bytes = 16 * milliseconds;
        let mut data = b"RIFF".to_vec();
        data.extend((36 + bytes).to_le_bytes());
        data.extend(b"WAVEfmt ");
        data.extend(16u32.to_le_bytes());
        data.extend([1u16, 1].map(u16::to_le_bytes).concat());
        data.extend([8000u32, 16_000].map(u32::to_le_bytes).concat());
        data.extend([2u16, 16].map(u16::to_le_bytes).concat());
        data.extend(b"data");
        data.extend(bytes.to_le_bytes());
        data.resize(data.len() + bytes as usize, 0);
        let path = self.0.join(name);
        std::fs::write(&path, data).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

fn immediate() -> DemoMediaStore {
    let store = DemoMediaStore::default();
    store.configure(|o| o.upload_step_delay = Duration::ZERO);
    store
}

fn upload(category_id: i32, file: &str, length: i64) -> MediaUploadRequest {
    MediaUploadRequest {
        category_id,
        file_name: file.to_owned(),
        length,
        ..Default::default()
    }
}

fn has(page: &MediaPageDto, id: i64) -> bool {
    page.items.iter().any(|i| i.id == id)
}

#[test]
fn demo_store_simulates_an_upload_detects_duplicates_and_deletes_for_good() {
    block_on(async {
        let folder = Folder::new("import");
        let store = immediate();
        assert!(store.can_upload());
        let name = "Cecilia Pascal - Villain.wav";
        let path = folder.wav(name, 2500);
        let steps = Arc::new(Mutex::new(Vec::new()));
        let seen = steps.clone();
        let progress: Progress<f64> = Arc::new(move |step| seen.lock().unwrap().push(step));
        let length = std::fs::metadata(&path).unwrap().len() as i64;
        let r = store.upload(&path, &upload(3, name, length), Some(&progress)).await.unwrap();
        assert_eq!(steps.lock().unwrap().len(), 10);
        assert_eq!(steps.lock().unwrap().last(), Some(&1.0));
        assert!(r.created);
        assert_eq!((r.item.artist.as_str(), r.item.title.as_str()), ("Cecilia Pascal", "Villain"));
        assert_eq!((r.item.category_id, r.item.category_name.as_deref()), (Some(3), Some("Gold")));
        assert!(
            (r.item.duration_ms - 2500).abs() <= 50,
            "duree lue dans le fichier : {}",
            r.item.duration_ms
        );
        assert_eq!(r.item.kind, ItemKind::Music);
        assert!(r.stored_path.ends_with(name));
        assert!(r.warning.unwrap().contains("très court"));
        let id = r.item.id;
        assert!(store.detail(id).await.unwrap().is_some());
        let gold = MediaQueryDto {
            category_id: Some(3),
            ..Default::default()
        };
        assert!(has(&store.page(&gold).await.unwrap(), id));

        let dup = store.upload(&path, &upload(1, name, 10), None).await.unwrap();
        assert!(!dup.created, "meme nom de fichier : doublon");
        assert_eq!(dup.item.id, id);

        let other = folder.wav("sans-tiret.wav", 1000);
        let typed = MediaUploadRequest {
            keep_file_tags: false,
            title: Some("Mon titre".to_owned()),
            artist: Some("Moi".to_owned()),
            ..upload(1, "sans-tiret.wav", 100)
        };
        let manual = store.upload(&other, &typed, None).await.unwrap();
        assert_eq!((manual.item.title.as_str(), manual.item.artist.as_str()), ("Mon titre", "Moi"));
        assert_eq!(guess_tags("sans-tiret.mp3"), (String::new(), "sans-tiret".to_owned()));
        assert_eq!(estimate_duration_ms(4_800_000), 300_000);

        // Annuler, c'est lacher le futur : rien n'est range.
        let before = store.tree().await.unwrap().total;
        store.configure(|o| o.upload_step_delay = Duration::from_secs(1));
        let abandoned = tokio::time::timeout(Duration::from_millis(20), store.upload(&other, &upload(1, "x.wav", 1), None)).await;
        assert!(abandoned.is_err());
        store.configure(|o| o.upload_step_delay = Duration::ZERO);
        assert_eq!(store.tree().await.unwrap().total, before);
        let absent = store.upload(&folder.0.join("absent.mp3"), &upload(1, "absent.mp3", 1), None).await;
        assert!(matches!(absent, Err(Error::FileNotFound(_))));
        assert!(matches!(
            store.upload(&other, &upload(999, "x.wav", 1), None).await,
            Err(Error::InvalidArgument(_))
        ));

        // Fiche hors diffusion (ancienne corbeille d'un serveur de moins de 1.24) : visible sous « trash », remise en diffusion.
        assert!(store.disable(id).await.unwrap());
        assert!(!store.disable(id).await.unwrap(), "deja hors diffusion");
        assert!(!store.detail(id).await.unwrap().unwrap().is_enabled);
        let trash = MediaQueryDto {
            filter: Some("trash".to_owned()),
            ..Default::default()
        };
        assert!(has(&store.page(&trash).await.unwrap(), id));
        assert!(
            !has(&store.page(&MediaQueryDto::default()).await.unwrap(), id),
            "exclu de la vue par defaut"
        );
        let tree = store.tree().await.unwrap();
        assert!(tree.nodes.iter().any(|n| n.filter.as_deref() == Some("trash") && n.count == 1));
        assert!(store.restore(id).await.unwrap());
        assert!(!store.restore(id).await.unwrap());
        assert!(!store.restore(123_456).await.unwrap(), "introuvable");

        // Suppression definitive : apercu sans ecriture, puis la demande confirmee.
        assert!(store.deletes_for_good());
        let preview = store
            .delete(&MediaDeleteRequest {
                ids: vec![id],
                confirmed: false,
            })
            .await
            .unwrap();
        assert!(!preview.applied);
        assert_eq!(
            preview.confirm_question.as_deref(),
            Some("Supprimer « Cecilia Pascal — Villain » ?")
        );
        assert!(store.detail(id).await.unwrap().is_some());
        let done = store
            .delete(&MediaDeleteRequest {
                ids: vec![id, 999_999],
                confirmed: true,
            })
            .await
            .unwrap();
        assert_eq!(done.deleted.iter().map(|d| d.id).collect::<Vec<_>>(), [id]);
        assert_eq!(done.ignored, 1);
        assert!(store.detail(id).await.unwrap().is_none());
    });
}

#[test]
fn the_duration_reader_is_used_and_an_unreadable_file_gets_an_estimated_length() {
    block_on(async {
        let folder = Folder::new("lecteur");
        let store = DemoMediaStore::new(&[], Some(Arc::new(|path: &str| path.ends_with("lu.mp3").then_some(61_000))));
        store.configure(|o| o.upload_step_delay = Duration::ZERO);
        for (name, expected) in [("lu.mp3", 61_000), ("illisible.mp3", 300_000)] {
            std::fs::write(folder.0.join(name), b"rien").unwrap();
            let added = store.upload(&folder.0.join(name), &upload(1, name, 4_800_000), None).await.unwrap();
            assert_eq!(added.item.duration_ms, expected, "{name}");
        }
    });
}

#[test]
fn demo_store_round_trips_manual_cues() {
    block_on(async {
        let store = DemoCueStore::new();
        store.register(7, "A", "B", TimeSpan::from_secs(200), None);
        let dto = store.get(7).await.unwrap().unwrap();
        assert_eq!(dto.waveform.unwrap().peaks.len(), 10_000);
        let saved = store
            .save(
                7,
                &ManualCuesDto {
                    segue_ms: Some(190_000),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(saved.effective.segue_ms, Some(190_000));
        let bad = ManualCuesDto {
            cue_in_ms: Some(199_990),
            segue_ms: Some(100),
            ..Default::default()
        };
        assert!(matches!(store.save(7, &bad).await, Err(Error::InvalidArgument(_))));
        assert_eq!(
            store.get(7).await.unwrap().unwrap().manual.segue_ms,
            Some(190_000),
            "un refus n'ecrit rien"
        );
        assert!(store.get(8).await.unwrap().is_none());
        assert!(matches!(
            store.save(8, &ManualCuesDto::default()).await,
            Err(Error::InvalidArgument(_))
        ));
    });
}

#[test]
fn cues_of_the_demo_library_are_kept_for_the_session() {
    block_on(async {
        let media: Arc<dyn MediaStore> = Arc::new(DemoMediaStore::default());
        let store = DemoMediaCueStore::new(media.clone());
        store
            .save(
                1,
                &ManualCuesDto {
                    cue_in_ms: Some(700),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(store.get(1).await.unwrap().unwrap().effective.cue_in_ms, 700);
        assert_eq!(DemoMediaCueStore::new(media).get(1).await.unwrap().unwrap().manual.cue_in_ms, None);
    });
}

#[test]
fn waves_never_fail_on_odd_lengths_and_silent_audition_says_it_is_unavailable() {
    for ms in [i32::MIN, -1, 0, 19] {
        assert_eq!(synthesize_peaks(i32::MIN, ms).len(), 1);
    }
    NoAudition.play("x.wav", 0, None, 0.0).unwrap();
    NoAudition.stop();
    assert!(!NoAudition.is_playing() && !NoAudition.is_available());
}

#[test]
fn a_file_on_another_folder_is_named_by_its_last_part() {
    block_on(async {
        let folder = Folder::new("chemin");
        let path = folder.wav("a.wav", 1000);
        let added = immediate()
            .upload(Path::new(&path), &upload(1, "sous/Un - Deux.wav", 1), None)
            .await
            .unwrap();
        assert_eq!((added.item.artist.as_str(), added.item.title.as_str()), ("Un", "Deux"));
    });
}
