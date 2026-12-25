//! Ou le poste trouve le son d'une pige pour l'ecouter au casque : le serveur, par une copie dans le cache du poste, ou la demonstration.

use std::{
    f64::consts::PI,
    fs, io,
    io::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::SystemTime,
};

use chrono::NaiveDate;
use radio_client_core::{Error, Progress, Result, aircheck_store::AircheckStore};
use radio_contracts::text;

use super::aircheck_media;
use crate::abstractions::{Answer, background};

/// Fichier d'ecoute d'une pige sur ce poste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AircheckListenFile {
    pub path: PathBuf,
    /// Duree lue dans le fichier.
    pub duration_ms: i32,
    /// Heure synthetisee (demonstration).
    pub is_simulated: bool,
}

/// L'heure a preparer.
#[derive(Debug, Clone)]
pub struct AircheckListenRequest {
    pub date: NaiveDate,
    pub hour: i32,
    pub file_name: String,
    pub size_bytes: i64,
}

pub trait AircheckListenSource {
    /// Prepare l'heure (telechargement ou synthese) et rend son fichier ; `progress` recoit 0..1. Lacher la reponse interrompt le telechargement.
    fn prepare(&self, request: AircheckListenRequest, progress: Progress<f64>) -> Answer<Result<AircheckListenFile>>;
}

/// Pige du serveur : copiee dans le cache du poste, reutilisee si elle y est deja avec la meme taille.
pub struct CachedAircheckListenSource {
    store: Arc<dyn AircheckStore>,
    folder: PathBuf,
}

impl CachedAircheckListenSource {
    /// Copies gardees : une heure pese ~58 Mo a 128 kb/s.
    pub const MAX_FILES: usize = 4;

    pub fn new(store: Arc<dyn AircheckStore>, folder: PathBuf) -> Self {
        Self { store, folder }
    }
}

impl AircheckListenSource for CachedAircheckListenSource {
    fn prepare(&self, request: AircheckListenRequest, progress: Progress<f64>) -> Answer<Result<AircheckListenFile>> {
        let (store, folder) = (self.store.clone(), self.folder.clone());
        Box::pin(background(async move {
            let path = folder.join(&request.file_name);
            let (wanted, size) = (path.clone(), request.size_bytes);
            let is_there = on_disk(move || {
                fs::create_dir_all(&folder)?;
                Ok(size > 0 && fs::metadata(&wanted).is_ok_and(|file| file.len() as i64 == size))
            });
            if !is_there.await? {
                store
                    .fetch_for_listening(request.date, request.hour, &path, Some(&progress))
                    .await?;
            }
            progress(1.0);
            on_disk(move || {
                // La derniere ecoutee est la derniere effacee.
                let _ = fs::File::options()
                    .append(true)
                    .open(&path)
                    .and_then(|file| file.set_modified(SystemTime::now()));
                trim(&path);
                let duration_ms = aircheck_media::duration_ms(&path);
                Ok(AircheckListenFile {
                    path,
                    duration_ms,
                    is_simulated: false,
                })
            })
            .await
        }))
    }
}

async fn on_disk<T: Send + 'static>(work: impl FnOnce() -> io::Result<T> + Send + 'static) -> Result<T> {
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => Ok(done?),
        Err(_) => Err(Error::InvalidOperation("lecture du fichier interrompue".to_owned())),
    }
}

/// Efface les copies les plus anciennes ; un fichier partiel attend sa reprise.
fn trim(keep: &Path) {
    let Some(entries) = keep.parent().and_then(|folder| fs::read_dir(folder).ok()) else {
        return;
    };
    let mut others: Vec<_> = entries
        .flatten()
        .filter(|entry| Some(&*entry.file_name()) != keep.file_name() && !is_partial(&entry.path()))
        .filter_map(|entry| {
            let file = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            Some((file.modified().ok()?, entry.path()))
        })
        .collect();
    others.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    for (_, path) in others.into_iter().skip(CachedAircheckListenSource::MAX_FILES - 1) {
        let _ = fs::remove_file(path);
    }
}

fn is_partial(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| text::eq_ignore_case(&extension.to_string_lossy(), "part"))
}

/// Echantillons par seconde de l'heure synthetisee.
const RATE: usize = 8000;
const HOUR_SECONDS: usize = 3600;

/// Demonstration : une heure d'antenne synthetisee une fois sur le poste (top horaire, virgules, nappes d'accords qui changent toutes les 8 s), 8 kHz mono. On
/// entend vraiment la position avancer, reculer, et l'extrait exporte. Le meme fichier sert a toutes les heures.
pub struct DemoAircheckListenSource {
    folder: PathBuf,
    /// Une synthese a la fois ; les suivantes trouvent le fichier.
    building: Arc<Mutex<()>>,
}

impl DemoAircheckListenSource {
    pub const FILE_NAME: &str = "pige-demonstration.wav";

    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            building: Arc::default(),
        }
    }
}

impl AircheckListenSource for DemoAircheckListenSource {
    fn prepare(&self, _request: AircheckListenRequest, progress: Progress<f64>) -> Answer<Result<AircheckListenFile>> {
        let (folder, building) = (self.folder.clone(), self.building.clone());
        Box::pin(background(async move {
            let report = progress.clone();
            let path = on_disk(move || {
                let _one = building.lock().unwrap_or_else(PoisonError::into_inner);
                synthesize(&folder, &report)
            });
            let path = path.await?;
            progress(1.0);
            Ok(AircheckListenFile {
                path,
                duration_ms: HOUR_SECONDS as i32 * 1000,
                is_simulated: true,
            })
        }))
    }
}

fn synthesize(folder: &Path, progress: &Progress<f64>) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let path = folder.join(DemoAircheckListenSource::FILE_NAME);
    let samples = RATE * HOUR_SECONDS;
    if fs::metadata(&path).is_ok_and(|file| file.len() == 44 + samples as u64) {
        return Ok(path);
    }
    // Blocs d'une seconde, frequences entieres : ils se raboutent sans claquement.
    let chords = [
        [131.0, 165.0, 196.0, 262.0],
        [110.0, 131.0, 165.0, 220.0],
        [87.0, 110.0, 131.0, 175.0],
        [98.0, 123.0, 147.0, 196.0],
    ]
    .map(chord);
    let (jingle, pips) = (arpeggio([523.0, 659.0, 784.0, 1047.0], 4), pips(6));
    let temporary = folder.join(format!("{}.part", DemoAircheckListenSource::FILE_NAME));
    let mut file = io::BufWriter::with_capacity(1 << 16, fs::File::create(&temporary)?);
    file.write_all(&wav_header(samples as u32))?;
    for second in 0..HOUR_SECONDS {
        let (minute, at) = (second / 60, second % 60 * RATE);
        file.write_all(match (minute, second % 60) {
            (0, ..6) => &pips[at..at + RATE],
            (_, ..4) if minute % 4 == 0 => &jingle[at..at + RATE],
            _ => &chords[second / 8 % chords.len()],
        })?;
        if second % 300 == 0 {
            progress(second as f64 / HOUR_SECONDS as f64);
        }
    }
    file.into_inner().map_err(io::IntoInnerError::into_error)?;
    fs::rename(&temporary, &path)?;
    Ok(path)
}

/// Un echantillon de 8 bits, sans signe.
fn sample(value: f64) -> u8 {
    (128.0 + value * 110.0).clamp(0.0, 255.0) as u8
}

fn chord(notes: [f64; 4]) -> Vec<u8> {
    let at = |i: usize| {
        let t = i as f64 / RATE as f64;
        let sum: f64 = notes.iter().fold(0.0, |sum, note| sum + (2.0 * PI * note * t).sin());
        // Deux battements par seconde.
        let pulse = 0.75 + 0.25 * (2.0 * PI * 2.0 * t).sin();
        sample(sum / notes.len() as f64 * 0.55 * pulse)
    };
    (0..RATE).map(at).collect()
}

fn arpeggio(notes: [f64; 4], seconds: usize) -> Vec<u8> {
    let at = |i: usize| {
        let t = i as f64 / RATE as f64;
        let mut sum = 0.0;
        for (n, note) in notes.iter().enumerate() {
            let local = t - n as f64 * 0.22;
            if local >= 0.0 {
                sum += (2.0 * PI * note * local).sin() * (-local / 0.9).exp();
            }
        }
        let fade = ((seconds as f64 - t) / 0.3).min(1.0);
        sample(sum * 0.35 * fade)
    };
    (0..RATE * seconds).map(at).collect()
}

/// Tops horaires : cinq courts, un long.
fn pips(seconds: usize) -> Vec<u8> {
    let at = |i: usize| {
        let t = i as f64 / RATE as f64;
        let second = t.floor();
        let length = if second < 5.0 { 0.1 } else { 0.5 };
        let is_on = t - second < length;
        sample(if is_on { (2.0 * PI * 1000.0 * t).sin() * 0.5 } else { 0.0 })
    };
    (0..RATE * seconds).map(at).collect()
}

/// WAV de 8 bits, mono.
fn wav_header(data_bytes: u32) -> [u8; 44] {
    let mut header = [0; 44];
    let mut write = |at: usize, bytes: &[u8]| header[at..at + bytes.len()].copy_from_slice(bytes);
    let rate = (RATE as u32).to_le_bytes();
    write(0, b"RIFF");
    write(4, &(36 + data_bytes).to_le_bytes());
    write(8, b"WAVEfmt ");
    write(16, &16u32.to_le_bytes());
    write(20, &1u16.to_le_bytes());
    write(22, &1u16.to_le_bytes());
    write(24, &rate);
    write(28, &rate);
    write(32, &1u16.to_le_bytes());
    write(34, &8u16.to_le_bytes());
    write(36, b"data");
    write(40, &data_bytes.to_le_bytes());
    header
}
