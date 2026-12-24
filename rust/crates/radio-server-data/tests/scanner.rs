//! Scan de bout en bout sur un dossier temporaire : WAV generes, et MP3 etiquete quand ffmpeg est la. Portage de `ScannerTests.cs`.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use common::{TestDatabase, add_station};
use radio_audio::analysis::AudioAnalyzer;
use radio_audio::{CancellationToken, FfmpegDecoderFactory};
use radio_server_data::scanning::{MediaScanner, MediaWatcher, ScanError, ScanOptions};
use radio_server_data::*;
use uuid::Uuid;

struct Fixture {
    database: TestDatabase,
    dir: PathBuf,
    station_id: i32,
}

impl Fixture {
    async fn new() -> Self {
        let database = TestDatabase::new().await;
        let station_id = add_station(&database.db, "T").await;
        let dir = std::env::temp_dir().join(format!("radio-scan-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        Self { database, dir, station_id }
    }

    fn scanner(&self, analyze: bool) -> MediaScanner {
        let ffmpeg = FfmpegDecoderFactory::locate().filter(|_| analyze);
        MediaScanner::new(
            self.database.db.clone(),
            ffmpeg.map(|f| Arc::new(AudioAnalyzer::new(Arc::new(FfmpegDecoderFactory::new(f))))),
        )
    }

    fn root(&self) -> ScanRoot {
        ScanRoot {
            id: 1,
            station_id: self.station_id,
            path: self.dir.to_str().unwrap().into(),
            ..Default::default()
        }
    }

    async fn scan(&self, analyze: bool) -> ScanRun {
        self.scanner(analyze)
            .scan(&self.root(), &ScanOptions::default(), None, &CancellationToken::new())
            .await
            .unwrap()
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_str().unwrap().to_owned()
    }

    async fn items(&self) -> Vec<MediaItem> {
        self.database
            .db
            .context()
            .query::<MediaItem>()
            .order_by("`FilePath`")
            .to_list()
            .await
            .unwrap()
    }

    async fn ending_with(&self, end: &str) -> MediaItem {
        let mut found = self.items().await;
        found.retain(|m| m.file_path.ends_with(end));
        assert_eq!(found.len(), 1, "{end}");
        found.remove(0)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn write_wav(path: impl AsRef<Path>, seconds: f64, amplitude: f64) {
    let rate = 48_000u32;
    let frames = (f64::from(rate) * seconds) as u32;
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + frames * 4).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 4).to_le_bytes());
    w.extend_from_slice(b"\x04\0\x10\0data");
    w.extend_from_slice(&(frames * 4).to_le_bytes());
    for n in 0..frames {
        let v = ((std::f64::consts::TAU * 440.0 * f64::from(n) / f64::from(rate)).sin() * amplitude * 32767.0) as i16;
        w.extend_from_slice(&v.to_le_bytes());
        w.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, w).unwrap();
}

#[tokio::test]
async fn scan_adds_files_reads_tags_marks_duplicates_and_missing() {
    let f = Fixture::new().await;
    write_wav(f.path("Artist A - Song One.wav"), 2.0, 0.3);
    write_wav(f.path("sub/Artist B - Song Two.wav"), 3.0, 0.2);
    std::fs::copy(f.path("Artist A - Song One.wav"), f.path("sub/copy of song one.wav")).unwrap();
    std::fs::write(f.path("notes.txt"), "ignore").unwrap();
    std::fs::write(f.path("._cache.wav"), "Mac").unwrap();

    let run = f.scan(true).await;
    assert_eq!((run.files_seen, run.added, run.errors, run.duplicates), (3, 3, 0, 1));
    assert!(run.finished_at.is_some());

    assert_eq!(f.items().await.len(), 3);
    let one = f.ending_with("Artist A - Song One.wav").await;
    assert_eq!((one.artist.as_str(), one.title.as_str()), ("Artist A", "Song One"));
    assert!((1900..=2100).contains(&one.duration_ms));
    assert_eq!(one.search_text, "artist a song one");
    assert!(one.content_hash.is_some());
    let copy = f.ending_with("copy of song one.wav").await;
    // Les deux fichiers sont analyses en parallele : l'un des deux est l'original, l'autre le doublon.
    let (original, duplicate) = if one.duplicate_of_id.is_none() {
        (&one, &copy)
    } else {
        (&copy, &one)
    };
    assert_eq!((original.duplicate_of_id, duplicate.duplicate_of_id), (None, Some(original.id)));
    if FfmpegDecoderFactory::locate().is_some() {
        assert!(one.analyzed_at.is_some());
        assert!((-20.0..=-8.0).contains(&one.loudness_lufs.unwrap()));
        assert!((0..=50).contains(&one.auto_cue_in_ms.unwrap()));
        assert!((1900..=2100).contains(&one.auto_cue_out_ms.unwrap()));
        let peaks = one.waveform_peaks.as_ref().unwrap();
        assert!((95..=105).contains(&peaks.len()), "2 s a 20 ms par colonne : {}", peaks.len());
        assert!(*peaks.iter().max().unwrap() > 100, "signal a -10 dBFS");
    }

    // Deuxieme passage sans changement : rien n'est reecrit.
    let run2 = f.scan(true).await;
    assert_eq!((run2.added, run2.updated), (0, 0));

    // Suppression et modification.
    std::fs::remove_file(f.path("sub/Artist B - Song Two.wav")).unwrap();
    write_wav(f.path("Artist A - Song One.wav"), 4.0, 0.3);
    let file = std::fs::File::options()
        .write(true)
        .open(f.path("Artist A - Song One.wav"))
        .unwrap();
    file.set_modified(SystemTime::now() + Duration::from_secs(60)).unwrap();
    let run3 = f.scan(true).await;
    assert_eq!((run3.missing, run3.updated), (1, 1));
    assert!(f.ending_with("Song Two.wav").await.is_missing);
    assert!((3900..=4100).contains(&f.ending_with("Artist A - Song One.wav").await.duration_ms));
    let mut ctx = f.database.db.context();
    assert_eq!(ctx.query::<ScanRun>().count().await.unwrap(), 3);
    // Un scan entier n'incremente qu'une fois la mediatheque, et pas du tout quand rien n'a change.
    assert_eq!(sync_versions::read(&mut ctx, f.station_id).await.unwrap()["media"], 2);
}

#[tokio::test]
async fn corrupted_file_is_counted_as_error_and_does_not_stop_the_scan() {
    let f = Fixture::new().await;
    write_wav(f.path("good.wav"), 1.0, 0.2);
    std::fs::write(f.path("bad.mp3"), [1, 2, 3, 4, 5, 6, 7, 8, 9]).unwrap();
    let run = f.scan(true).await;
    assert_eq!(run.files_seen, 2);
    assert!(run.added >= 1);
    f.ending_with("good.wav").await;
}

#[tokio::test]
async fn tags_are_read_from_mp3_when_ffmpeg_is_available() {
    let Some(ffmpeg) = FfmpegDecoderFactory::locate() else { return };
    let f = Fixture::new().await;
    let (wav, mp3) = (f.path("src.wav"), f.path("tagged.mp3"));
    write_wav(&wav, 2.0, 0.3);
    let mut command = Command::new(ffmpeg);
    command.args(["-loglevel", "error", "-y", "-i", &wav]);
    for tag in [
        "title=Houdini",
        "artist=Dua Lipa",
        "album=Radical Optimism",
        "date=2023",
        "genre=Pop",
        "TBPM=117",
        "publisher=Warner",
    ] {
        command.args(["-metadata", tag]);
    }
    assert!(
        command
            .args(["-codec:a", "libmp3lame", "-b:a", "128k", &mp3])
            .status()
            .unwrap()
            .success()
    );
    std::fs::remove_file(wav).unwrap();

    f.scan(false).await;
    let items = f.items().await;
    let [m] = &items[..] else { panic!("{} fiches", items.len()) };
    assert_eq!(
        (m.title.as_str(), m.artist.as_str(), m.album.as_deref()),
        ("Houdini", "Dua Lipa", Some("Radical Optimism"))
    );
    assert_eq!((m.year, m.genre.as_deref(), m.bpm), (Some(2023), Some("Pop"), Some(117)));
    assert!(m.codec.as_ref().unwrap().contains("MPEG"));
    assert!((100..=160).contains(&m.bitrate_kbps.unwrap()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watcher_picks_up_new_and_deleted_files() {
    let f = Fixture::new().await;
    let processed = Arc::new(Mutex::new(Vec::<(String, bool)>::new()));
    let seen = {
        let processed = Arc::clone(&processed);
        Arc::new(move |path: &str, item: Option<&MediaItem>| processed.lock().unwrap().push((path.to_owned(), item.is_some())))
    };
    let watcher = MediaWatcher::new(f.root(), f.scanner(false), Some(Duration::from_millis(300)), Vec::new(), Some(seen)).unwrap();
    let wait_for = async |count: usize| {
        for _ in 0..200 {
            if processed.lock().unwrap().len() >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("rien apres 10 s : {:?}", processed.lock().unwrap());
    };

    let file = f.path("Live - New Track.wav");
    write_wav(&file, 1.0, 0.2);
    wait_for(1).await;
    assert_eq!(f.ending_with(".wav").await.title, "New Track");

    std::fs::remove_file(&file).unwrap();
    wait_for(2).await;
    assert!(f.ending_with(".wav").await.is_missing);
    assert!(!watcher.overflow_detected());
    assert_eq!(watcher.pending_count(), 0);
    watcher.stop().await;
}

/// ADR-0049 : la racine d'une autre station, rangee sous celle-ci, n'est pas parcourue.
#[tokio::test]
async fn the_root_of_another_station_below_this_one_is_skipped() {
    let f = Fixture::new().await;
    let other = add_station(&f.database.db, "AUTRE").await;
    let mut below = ScanRoot {
        station_id: other,
        path: f.path("sub"),
        ..Default::default()
    };
    f.database.db.context().add(&mut below).await.unwrap();
    write_wav(f.path("ici.wav"), 0.2, 0.2);
    write_wav(f.path("sub/ailleurs.wav"), 0.2, 0.2);

    let foreign = MediaScanner::foreign_roots_under(&f.database.db, &f.root()).await.unwrap();
    assert_eq!(foreign, [format!("{}/", f.path("sub"))]);
    assert!(MediaScanner::is_under_any(&f.path("sub/ailleurs.wav"), &foreign));
    assert!(!MediaScanner::is_under_any(&f.path("subtil.wav"), &foreign));
    assert_eq!(f.scan(false).await.files_seen, 1);
    f.ending_with("ici.wav").await;
}

/// L'ajout depuis un poste (ADR-0035) pose un titre : ni la surveillance ni un scan qui garde les metadonnees ne le remplacent.
#[tokio::test]
async fn a_curated_title_survives_the_next_scans() {
    let f = Fixture::new().await;
    let file = f.path("Artiste - Titre du fichier.wav");
    write_wav(&file, 0.5, 0.2);
    let none = CancellationToken::new();
    let scanner = f.scanner(false);
    let added = scanner.scan_file(&f.root(), &file, false, false, &none).await.unwrap().unwrap();
    assert_eq!(added.title, "Titre du fichier");
    let mut ctx = f.database.db.context();
    let mut row = ctx.query::<MediaItem>().tracked_first().await.unwrap().unwrap();
    row.title = "Titre choisi".into();
    ctx.update(&mut row).await.unwrap();

    write_wav(&file, 1.0, 0.2);
    let kept = scanner.scan_file(&f.root(), &file, false, true, &none).await.unwrap().unwrap();
    assert_eq!((kept.title.as_str(), kept.id), ("Titre choisi", added.id));
    assert!((900..=1100).contains(&kept.duration_ms), "le format suit le fichier");
    let force = ScanOptions {
        force_reanalyze: true,
        keep_metadata: true,
        ..Default::default()
    };
    scanner.scan(&f.root(), &force, None, &none).await.unwrap();
    assert_eq!(f.ending_with(".wav").await.title, "Titre choisi");

    std::fs::remove_file(&file).unwrap();
    assert!(scanner.scan_file(&f.root(), &file, false, false, &none).await.unwrap().is_none());
    assert!(f.ending_with(".wav").await.is_missing);
}

#[tokio::test]
async fn a_cancelled_scan_stops_and_marks_nothing_missing() {
    let f = Fixture::new().await;
    write_wav(f.path("a.wav"), 0.2, 0.2);
    f.scan(false).await;
    std::fs::remove_file(f.path("a.wav")).unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let result = f.scanner(false).scan(&f.root(), &ScanOptions::default(), None, &cancel).await;
    assert!(matches!(result, Err(ScanError::Canceled)), "{result:?}");
    assert!(!f.ending_with("a.wav").await.is_missing);
}
