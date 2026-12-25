//! Fichiers des voice tracks : nom reserve, ecriture sous un nom provisoire, format lu dans l'entete.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use radio_contracts::{DateTime, text, voice_track_conventions};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use unicode_normalization::UnicodeNormalization;

use crate::error::{CoreError, Result};
use crate::support::{file_stem, with_path};

/// Fichier efface quand on l'abandonne, sauf si on le garde.
#[derive(Debug)]
pub(super) struct Abandoned(Option<PathBuf>);

impl Abandoned {
    pub fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Abandoned {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            try_delete(path);
        }
    }
}

/// Prise recue, rangee sous son nom definitif ; effacee si elle n'est pas gardee.
#[derive(Debug)]
pub(super) struct Stored {
    pub path: PathBuf,
    pub size: i64,
    pub file: Abandoned,
}

/// Range le contenu de `wav` dans `directory` : ecriture dans un `.tmp` puis renommage (jamais de fichier a moitie ecrit visible). Rien ne reste si la reception echoue
/// ou si l'appelant l'abandonne.
pub(super) async fn store(
    directory: &Path,
    recorded_at: DateTime,
    proposed: &str,
    mut wav: impl AsyncRead + Send + Unpin,
) -> Result<Stored> {
    with_path(directory, tokio::fs::create_dir_all(directory).await)?;
    let (path, part, file) = open_reserved(directory, recorded_at, proposed)?;
    let abandoned = Abandoned(Some(part.clone()));
    let mut file = tokio::fs::File::from_std(file);
    let mut buffer = vec![0; 1 << 16];
    let mut size = 0;
    loop {
        let read = wav.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        with_path(&part, file.write_all(&buffer[..read]).await)?;
        size += read as i64;
    }
    with_path(&part, file.flush().await)?;
    drop(file);
    if size == 0 {
        return Err(CoreError::argument("Le contenu WAV est vide."));
    }
    with_path(&path, std::fs::rename(&part, &path))?;
    abandoned.keep();
    Ok(Stored {
        file: Abandoned(Some(path.clone())),
        path,
        size,
    })
}

/// Reserve un nom de fichier definitif libre (« yyyyMMdd-HHmmss-<nom sur>.wav », suffixe numerique en cas de collision) en creant son `.tmp` : c'est lui qui reserve le
/// nom, deux enregistrements simultanes ne peuvent pas se le disputer. Un `.tmp` deja present (enregistrement concurrent ou reste d'un plantage) fait passer au nom
/// suivant : il n'est jamais ecrase ni supprime.
fn open_reserved(directory: &Path, recorded_at: DateTime, proposed: &str) -> io::Result<(PathBuf, PathBuf, File)> {
    const MAX_ATTEMPTS: u32 = 1000;
    let stem = safe_segment(file_stem(proposed), "vt");
    let base = format!("{}-{}", recorded_at.naive().format("%Y%m%d-%H%M%S"), text::truncate(&stem, 80));
    let mut n = 0;
    loop {
        n += 1;
        let suffix = if n == 1 { String::new() } else { format!("-{n}") };
        let path = directory.join(format!("{base}{suffix}{}", voice_track_conventions::FILE_EXTENSION));
        if path.exists() {
            continue;
        }
        let part = directory.join(format!("{base}{suffix}{}.tmp", voice_track_conventions::FILE_EXTENSION));
        match File::create_new(&part) {
            // Un autre enregistrement a pu prendre ce nom juste avant la reservation : le renommage l'ecraserait.
            Ok(_) if path.exists() => {
                try_delete(&part);
            }
            Ok(file) => return Ok((path, part, file)),
            // Nom pris par un autre enregistrement : on essaie le suivant. Toute autre erreur (disque plein, dossier disparu) remonte.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && n < MAX_ATTEMPTS => {}
            Err(error) => return with_path(&part, Err(error)),
        }
    }
}

/// Supprime un fichier s'il existe ; faux s'il resiste.
pub(super) fn try_delete(path: &Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(error) => {
            tracing::warn!("Voice track : suppression impossible de {} : {error}", path.display());
            false
        }
    }
}

/// Segment de chemin sur : lettres, chiffres, '-', '_' et '.', sans accent, separateur ni caractere de controle ; `fallback` si vide.
pub fn safe_segment(value: &str, fallback: &str) -> String {
    let safe = |c: char| match c {
        c if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') => Some(c),
        c if c.is_whitespace() || matches!(c, '\'' | '/' | '\\') => Some('_'),
        _ => None,
    };
    let segment: String = value.trim().nfd().filter_map(safe).collect();
    let segment = segment.trim_matches(['.', '_', '-']);
    if segment.is_empty() {
        fallback.to_owned()
    } else {
        segment.to_owned()
    }
}

/// Frequence, canaux et bits d'un WAV.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WavFormat {
    pub sample_rate: Option<i32>,
    pub channels: Option<i32>,
    pub bits: Option<i32>,
}

impl WavFormat {
    pub fn bitrate_kbps(&self) -> Option<i32> {
        let bits = i64::from(self.sample_rate?) * i64::from(self.channels?) * i64::from(self.bits?);
        Some((bits / 1000) as i32)
    }
}

/// Lit le bloc « fmt » d'un WAV (RIFF) ; vide si l'entete n'est pas reconnue ou le fichier illisible.
pub fn read_wav_format(path: &Path) -> WavFormat {
    find_format(path).ok().flatten().unwrap_or_default()
}

fn find_format(path: &Path) -> io::Result<Option<WavFormat>> {
    let mut file = File::open(path)?;
    let mut head = [0; 12];
    file.read_exact(&mut head)?;
    if &head[..4] != b"RIFF" || &head[8..] != b"WAVE" {
        return Ok(None);
    }
    loop {
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)?;
        let length = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        if &chunk[..4] == b"fmt " {
            let mut fmt = [0; 16];
            if length < 16 {
                return Ok(None);
            }
            file.read_exact(&mut fmt)?;
            let word = |at: usize| i32::from(u16::from_le_bytes([fmt[at], fmt[at + 1]]));
            let rate = i32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
            let positive = |value: i32| (value > 0).then_some(value);
            return Ok(Some(WavFormat {
                sample_rate: positive(rate),
                channels: positive(word(2)),
                bits: positive(word(14)),
            }));
        }
        file.seek(SeekFrom::Current(i64::from(length) + i64::from(length & 1)))?;
    }
}
