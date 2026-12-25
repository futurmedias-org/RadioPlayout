use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::audio_format::AudioFormat;
use crate::error::AudioError;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum WavSampleFormat {
    Pcm16 = 16,
    #[default]
    Pcm24 = 24,
    Float32 = 32,
}

impl WavSampleFormat {
    pub fn bits(self) -> usize {
        self as usize
    }
}

const CHUNK_FRAMES: usize = 4096;
const BUFFER_BYTES: usize = 1 << 16;

/// Ecriture en flux d'un fichier WAV (RIFF) a partir de float32 entrelaces. Le fichier est ecrit dans
/// `<chemin>.tmp` puis renomme atomiquement a la fermeture, apres finalisation de l'en-tete : un lecteur ne
/// voit jamais un fichier incomplet au chemin final. Thread unique (celui de l'ecriture disque), jamais le thread RT.
///
/// Le `drop` ferme et finalise, comme le `Dispose` de la version C# ; appeler [`close`](Self::close) pour voir l'erreur eventuelle.
pub struct WavWriter {
    path: PathBuf,
    temp_path: PathBuf,
    format: AudioFormat,
    sample_format: WavSampleFormat,
    stream: Option<BufWriter<File>>,
    scratch: Vec<u8>,
    data_size_pos: u64,
    /// Position du nombre de frames du chunk `fact` ; `None` sans ce chunk.
    fact_frames_pos: Option<u64>,
    frames: i64,
}

impl WavWriter {
    pub fn create(path: impl AsRef<Path>, format: AudioFormat, sample_format: WavSampleFormat) -> Result<Self, AudioError> {
        let path = path.as_ref();
        if path.to_string_lossy().trim().is_empty() {
            return Err(AudioError::InvalidArgument("Chemin de fichier vide.".to_owned()));
        }
        if !format.is_valid() {
            return Err(AudioError::InvalidArgument("Format invalide.".to_owned()));
        }
        let context = || format!("Création du fichier « {} » impossible", path.display());
        let full = std::path::absolute(path).map_err(|e| AudioError::io(context(), e))?;
        let mut temp = full.clone().into_os_string();
        temp.push(".tmp");
        let temp_path = PathBuf::from(temp);
        if let Some(dir) = full.parent() {
            fs::create_dir_all(dir).map_err(|e| AudioError::io(context(), e))?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp_path)
            .map_err(|e| AudioError::io(context(), e))?;
        let mut writer = WavWriter {
            path: full,
            temp_path,
            format,
            sample_format,
            stream: Some(BufWriter::with_capacity(BUFFER_BYTES, file)),
            scratch: Vec::with_capacity(CHUNK_FRAMES * format.channels * sample_format.bits() / 8),
            data_size_pos: 0,
            fact_frames_pos: None,
            frames: 0,
        };
        if let Err(e) = writer.write_header() {
            writer.abort();
            return Err(AudioError::io(context(), e));
        }
        Ok(writer)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn temp_path(&self) -> &Path {
        &self.temp_path
    }

    pub fn format(&self) -> AudioFormat {
        self.format
    }

    pub fn sample_format(&self) -> WavSampleFormat {
        self.sample_format
    }

    pub fn is_open(&self) -> bool {
        self.stream.is_some()
    }

    /// Frames ecrites jusqu'ici.
    pub fn frames_written(&self) -> i64 {
        self.frames
    }

    pub fn block_align(&self) -> usize {
        self.format.channels * self.sample_format.bits() / 8
    }

    /// Taille de l'en-tete en octets (position du premier echantillon).
    pub fn header_bytes(&self) -> usize {
        if self.sample_format == WavSampleFormat::Float32 { 58 } else { 44 }
    }

    fn write_header(&mut self) -> std::io::Result<()> {
        let is_float = self.sample_format == WavSampleFormat::Float32;
        let block_align = self.block_align() as u16;
        let rate = self.format.sample_rate;
        let mut h: Vec<u8> = Vec::with_capacity(64);
        h.extend(b"RIFF");
        h.extend(0u32.to_le_bytes()); // taille RIFF, finalisee a la fermeture
        h.extend(b"WAVE");
        h.extend(b"fmt ");
        h.extend(if is_float { 18u32 } else { 16 }.to_le_bytes());
        h.extend(if is_float { 3u16 } else { 1 }.to_le_bytes()); // WAVE_FORMAT_IEEE_FLOAT / PCM
        h.extend((self.format.channels as u16).to_le_bytes());
        h.extend(rate.to_le_bytes());
        h.extend((rate * u32::from(block_align)).to_le_bytes());
        h.extend(block_align.to_le_bytes());
        h.extend((self.sample_format as u16).to_le_bytes());
        if is_float {
            h.extend(0u16.to_le_bytes()); // cbSize
            h.extend(b"fact");
            h.extend(4u32.to_le_bytes());
            self.fact_frames_pos = Some(h.len() as u64);
            h.extend(0u32.to_le_bytes()); // frames, finalise
        }
        h.extend(b"data");
        self.data_size_pos = h.len() as u64;
        h.extend(0u32.to_le_bytes()); // taille data, finalisee
        match &mut self.stream {
            Some(stream) => stream.write_all(&h),
            None => Ok(()),
        }
    }

    /// Ecrit `frames` frames entrelacees (conversion et clip vers le format cible).
    pub fn write(&mut self, interleaved: &[f32], frames: usize) -> Result<(), AudioError> {
        let channels = self.format.channels;
        let Some(stream) = &mut self.stream else {
            return Err(AudioError::Disposed("WavWriter"));
        };
        let Some(samples) = interleaved.get(..frames * channels) else {
            return Err(AudioError::InvalidArgument("Bloc plus court que frames * canaux.".to_owned()));
        };
        for chunk in samples.chunks(CHUNK_FRAMES * channels) {
            self.scratch.clear();
            convert(chunk, self.sample_format, &mut self.scratch);
            stream.write_all(&self.scratch)?;
        }
        self.frames += frames as i64;
        Ok(())
    }

    /// Finalise l'en-tete, ferme le flux et renomme le fichier temporaire vers le chemin final. Sans effet la seconde fois.
    pub fn close(&mut self) -> Result<(), AudioError> {
        let Some(stream) = self.stream.take() else { return Ok(()) };
        self.finalize(stream)
            .map_err(|e| AudioError::io(format!("Finalisation du fichier « {} » impossible", self.path.display()), e))
    }

    fn finalize(&self, mut stream: BufWriter<File>) -> std::io::Result<()> {
        let clip = |v: u64| u32::try_from(v).unwrap_or(u32::MAX).to_le_bytes();
        let data_bytes = self.frames as u64 * self.block_align() as u64;
        let length = stream.seek(SeekFrom::End(0))?;
        stream.seek(SeekFrom::Start(4))?;
        stream.write_all(&clip(length - 8))?;
        if let Some(pos) = self.fact_frames_pos {
            stream.seek(SeekFrom::Start(pos))?;
            stream.write_all(&clip(self.frames as u64))?;
        }
        stream.seek(SeekFrom::Start(self.data_size_pos))?;
        stream.write_all(&clip(data_bytes))?;
        stream.flush()?;
        stream.get_ref().sync_all()?;
        drop(stream);
        fs::rename(&self.temp_path, &self.path)
    }

    /// Abandonne : ferme et supprime le fichier temporaire, rien n'apparait au chemin final.
    pub fn abort(&mut self) {
        if let Some(stream) = self.stream.take() {
            drop(stream.into_parts().0); // sans vider le tampon : le fichier disparait
            let _ = fs::remove_file(&self.temp_path);
        }
    }
}

impl Drop for WavWriter {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn convert(samples: &[f32], format: WavSampleFormat, out: &mut Vec<u8>) {
    match format {
        WavSampleFormat::Float32 => out.extend(samples.iter().flat_map(|v| v.to_le_bytes())),
        WavSampleFormat::Pcm24 => {
            for v in samples {
                let bytes = ((v.clamp(-1.0, 1.0) * 8_388_607.0).round_ties_even() as i32).to_le_bytes();
                out.extend_from_slice(&bytes[..3]);
            }
        }
        WavSampleFormat::Pcm16 => {
            for v in samples {
                out.extend(((v.clamp(-1.0, 1.0) * 32767.0).round_ties_even() as i16).to_le_bytes());
            }
        }
    }
}
