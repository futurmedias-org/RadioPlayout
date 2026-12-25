//! Decodage des fichiers par Media Foundation (MP3, AAC, M4A, WMA).

use std::ptr::null_mut;
use std::slice;
use std::sync::OnceLock;

use radio_audio::AudioError;
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSample, IMFSourceReader, MF_E_ATTRIBUTENOTFOUND, MF_E_INVALIDMEDIATYPE, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_VERSION, MFAudioFormat_AAC,
    MFAudioFormat_Float, MFAudioFormat_PCM, MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio, MFSTARTUP_FULL, MFStartup,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::{Error, GUID, HSTRING};

use super::keep_com_alive;
use crate::naudio::core_audio::DeviceError;
use crate::naudio::media_foundation_reader::{MediaFoundationReader, MediaSource};
use crate::naudio::wave_format::WaveFormat;
use crate::naudio::wave_stream::WaveStream;

const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

fn failed(error: Error) -> AudioError {
    DeviceError::from(error).into()
}

/// Demarre Media Foundation une fois ; il reste demarre autant que le processus.
fn start() -> Result<(), AudioError> {
    static STARTED: OnceLock<Result<(), Error>> = OnceLock::new();
    keep_com_alive();
    // SAFETY: COM est actif pour tout le processus.
    STARTED
        .get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) })
        .clone()
        .map_err(failed)
}

pub(crate) fn open_media_file(path: &str) -> Result<Box<dyn WaveStream>, AudioError> {
    start()?;
    let source = SourceReader(create_reader(path).map_err(failed)?);
    Ok(Box::new(MediaFoundationReader::new(Box::new(source))?))
}

/// Lecteur qui rend du PCM, avec les canaux et la frequence du fichier.
fn create_reader(path: &str) -> Result<IMFSourceReader, Error> {
    // SAFETY: appels COM ; les textes et les GUID vivent pendant l'appel.
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(AUDIO, true)?;

        let current = reader.GetCurrentMediaType(AUDIO)?;
        let channels = current.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?;
        let sample_rate = current.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
        let wanted = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        // Sans cela, Windows 10 se trompe sur des fichiers mono a basse frequence.
        set_layout(&wanted, channels, sample_rate)?;
        match reader.SetCurrentMediaType(AUDIO, None, &wanted) {
            // Le HE-AAC annonce la moitie de sa frequence, et sa version 2 un seul canal.
            Err(e) if e.code() == MF_E_INVALIDMEDIATYPE && channels == 1 && current.GetGUID(&MF_MT_SUBTYPE)? == MFAudioFormat_AAC => {
                set_layout(&wanted, 2 * channels, 2 * sample_rate)?;
                reader.SetCurrentMediaType(AUDIO, None, &wanted)?;
            }
            result => result?,
        }
        Ok(reader)
    }
}

fn set_layout(media_type: &IMFMediaType, channels: u32, sample_rate: u32) -> Result<(), Error> {
    // SAFETY: cles statiques.
    unsafe {
        media_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels)?;
        media_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sample_rate)
    }
}

struct SourceReader(IMFSourceReader);

// SAFETY: les objets de Media Foundation n'appartiennent a aucun thread ; `&mut self` et le verrou du lecteur serialisent les appels.
unsafe impl Send for SourceReader {}

impl MediaSource for SourceReader {
    fn format(&self) -> Result<WaveFormat, AudioError> {
        // SAFETY: appels COM, cles statiques.
        let read = || unsafe {
            let current = self.0.GetCurrentMediaType(AUDIO)?;
            Ok((
                current.GetGUID(&MF_MT_SUBTYPE)?,
                current.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?,
                current.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE)?,
                current.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?,
            ))
        };
        let (sub_type, channels, bits, sample_rate): (GUID, _, _, _) = read().map_err(failed)?;
        if sub_type == MFAudioFormat_PCM {
            Ok(WaveFormat::pcm(sample_rate, bits as u16, channels as u16))
        } else if sub_type == MFAudioFormat_Float {
            Ok(WaveFormat::ieee_float(sample_rate, channels as u16))
        } else {
            Err(AudioError::InvalidData(format!("Unsupported audio sub Type {sub_type:?}")))
        }
    }

    fn duration(&self) -> Result<Option<i64>, AudioError> {
        // SAFETY: cle statique ; la valeur rendue est a nous et se libere au `drop`.
        match unsafe {
            self.0
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
        } {
            // SAFETY: cet attribut est un entier de 64 bits.
            Ok(value) => Ok(Some(unsafe { value.Anonymous.Anonymous.Anonymous.hVal })),
            Err(e) if e.code() == MF_E_ATTRIBUTENOTFOUND => Ok(None),
            Err(e) => Err(failed(e)),
        }
    }

    fn seek(&mut self, time: i64) -> Result<(), AudioError> {
        // SAFETY: GUID nul : temps en unites de 100 ns, dans un entier de 64 bits.
        unsafe { self.0.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(time)) }.map_err(failed)
    }

    fn read_sample(&mut self, block: &mut Vec<u8>) -> Result<(u32, bool), AudioError> {
        let (mut stream, mut flags, mut time) = (0, 0, 0);
        let mut sample: Option<IMFSample> = None;
        // SAFETY: adresses locales, valables pendant l'appel.
        unsafe {
            self.0
                .ReadSample(AUDIO, 0, Some(&mut stream), Some(&mut flags), Some(&mut time), Some(&mut sample))
        }
        .map_err(failed)?;
        let Some(sample) = sample else { return Ok((flags, false)) };
        // SAFETY: entre `Lock` et `Unlock`, `data` designe `length` octets.
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer().map_err(failed)?;
            let (mut data, mut length) = (null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut length)).map_err(failed)?;
            block.clear();
            block.extend_from_slice(slice::from_raw_parts(data, length as usize));
            buffer.Unlock().map_err(failed)?;
        }
        Ok((flags, true))
    }
}
