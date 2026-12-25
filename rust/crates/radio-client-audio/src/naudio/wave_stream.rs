use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use radio_audio::AudioError;

use super::wave_format::WaveFormat;

/// Flux d'octets positionnable dans un format donne (`WaveStream` de NAudio). Positions et longueurs en octets.
pub(crate) trait WaveStream: Send {
    fn wave_format(&self) -> &WaveFormat;
    fn length(&self) -> i64;
    fn position(&self) -> i64;
    fn set_position(&mut self, position: i64) -> Result<(), AudioError>;
    /// Lit au plus la taille du tampon ; 0 en fin de flux.
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, AudioError>;
}

/// Bloc de donnees d'un fichier WAV ou AIFF : la partie commune aux deux lecteurs.
pub(crate) struct DataChunk {
    file: File,
    start: i64,
    length: i64,
    position: i64,
    block_align: i64,
}

impl DataChunk {
    pub fn new(file: File, start: i64, length: i64, format: &WaveFormat) -> Result<Self, AudioError> {
        if format.block_align == 0 || format.channels == 0 {
            return Err(AudioError::InvalidData("Attempted to divide by zero.".to_owned()));
        }
        let mut chunk = DataChunk {
            file,
            start,
            length,
            position: 0,
            block_align: format.block_align.into(),
        };
        chunk.set_position(0)?;
        Ok(chunk)
    }

    pub fn length(&self) -> i64 {
        self.length
    }

    pub fn position(&self) -> i64 {
        self.position
    }

    /// Borne a la fin et ramene au debut d'un bloc.
    pub fn set_position(&mut self, position: i64) -> Result<(), AudioError> {
        let position = position.min(self.length);
        let position = position - position % self.block_align;
        let absolute = u64::try_from(position + self.start)
            .map_err(|_| AudioError::InvalidArgument("Position avant le début du fichier.".to_owned()))?;
        self.file.seek(SeekFrom::Start(absolute))?;
        self.position = position;
        Ok(())
    }

    pub fn read(&mut self, buffer: &mut [u8]) -> Result<usize, AudioError> {
        if buffer.len() as i64 % self.block_align != 0 {
            return Err(AudioError::InvalidArgument(format!(
                "Must read complete blocks: requested {}, block align is {}",
                buffer.len(),
                self.block_align
            )));
        }
        // Il y a parfois autre chose dans le fichier apres le bloc de donnees.
        let left = usize::try_from(self.length - self.position).unwrap_or(0);
        let count = buffer.len().min(left);
        let read = read_full(&mut self.file, &mut buffer[..count])?;
        self.position += read as i64;
        Ok(read)
    }
}

/// Lit jusqu'a remplir le tampon ou atteindre la fin du fichier.
pub(crate) fn read_full(file: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// Lecture d'un en-tete ; une fin de fichier au milieu est une erreur.
pub(crate) fn header_bytes<const N: usize>(reader: &mut impl Read) -> Result<[u8; N], AudioError> {
    let mut bytes = [0; N];
    match reader.read_exact(&mut bytes) {
        Ok(()) => Ok(bytes),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
            Err(AudioError::InvalidData("Unable to read beyond the end of the stream.".to_owned()))
        }
        Err(e) => Err(e.into()),
    }
}
