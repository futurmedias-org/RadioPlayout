//! Codecs ACM.

use std::mem::zeroed;
use std::ptr::null_mut;

use radio_audio::AudioError;
use windows::Win32::Media::Audio::{
    ACM_FORMATSUGGESTF_WFORMATTAG, ACM_STREAMCONVERTF_BLOCKALIGN, ACM_STREAMCONVERTF_START, ACM_STREAMOPENF_NONREALTIME,
    ACM_STREAMSIZEF_SOURCE, ACMSTREAMHEADER, HACMSTREAM, acmFormatSuggest, acmStreamClose, acmStreamConvert, acmStreamOpen,
    acmStreamPrepareHeader, acmStreamSize, acmStreamUnprepareHeader,
};

use crate::naudio::wave_format::{HEADER_BYTES, WaveFormat};
use crate::naudio::wave_format_conversion::{Codec, CodecManager, acm_error};

struct Acm;

pub(crate) fn codecs() -> &'static dyn CodecManager {
    &Acm
}

fn check(code: u32, function: &str) -> Result<(), AudioError> {
    if code == 0 { Ok(()) } else { Err(acm_error(code, function)) }
}

impl CodecManager for Acm {
    fn suggest_pcm(&self, compressed: &WaveFormat) -> Result<WaveFormat, AudioError> {
        let mut source = compressed.to_bytes();
        let mut suggested = WaveFormat::pcm(compressed.sample_rate, 16, compressed.channels).to_bytes();
        // SAFETY: les deux tampons ont la disposition de `WAVEFORMATEX` ; la taille du second est donnee.
        let code = unsafe {
            acmFormatSuggest(
                Default::default(),
                source.as_mut_ptr().cast(),
                suggested.as_mut_ptr().cast(),
                HEADER_BYTES as u32,
                ACM_FORMATSUGGESTF_WFORMATTAG as u32,
            )
        };
        check(code, "acmFormatSuggest")?;
        WaveFormat::from_bytes(&suggested).ok_or_else(|| acm_error(8, "acmFormatSuggest"))
    }

    fn open(&self, source: &WaveFormat, target: &WaveFormat, source_bytes: usize) -> Result<Box<dyn Codec>, AudioError> {
        let (mut from, mut to) = (source.to_bytes(), target.to_bytes());
        let mut stream = HACMSTREAM::default();
        // SAFETY: formats comme dans `suggest_pcm`, lus pendant l'appel seulement ; ni filtre, ni rappel.
        let code = unsafe {
            acmStreamOpen(
                &mut stream,
                Default::default(),
                from.as_mut_ptr().cast(),
                to.as_mut_ptr().cast(),
                null_mut(),
                0,
                0,
                ACM_STREAMOPENF_NONREALTIME,
            )
        };
        check(code, "acmStreamOpen")?;
        let mut stream = AcmStream {
            stream,
            source: vec![0; source_bytes],
            target: Vec::new(),
        };
        let mut target_bytes = 0;
        // SAFETY: flux ouvert, adresse locale.
        let code = unsafe { acmStreamSize(stream.stream, source_bytes as u32, &mut target_bytes, ACM_STREAMSIZEF_SOURCE as u32) };
        check(code, "acmStreamSize")?;
        stream.target = vec![0; target_bytes as usize];
        Ok(Box::new(stream))
    }
}

struct AcmStream {
    stream: HACMSTREAM,
    source: Vec<u8>,
    target: Vec<u8>,
}

// SAFETY: un flux ACM n'appartient a aucun thread ; `&mut self` interdit deux conversions a la fois.
unsafe impl Send for AcmStream {}

impl Codec for AcmStream {
    fn source(&mut self) -> &mut [u8] {
        &mut self.source
    }

    fn target(&self) -> &[u8] {
        &self.target
    }

    fn convert(&mut self, bytes: usize, first: bool) -> Result<(usize, usize), AudioError> {
        let size = size_of::<ACMSTREAMHEADER>() as u32;
        // SAFETY: structure de nombres et d'adresses, dont zero est une valeur valable.
        let mut header: ACMSTREAMHEADER = unsafe { zeroed() };
        header.cbStruct = size;
        header.pbSrc = self.source.as_mut_ptr();
        header.cbSrcLength = self.source.len() as u32;
        header.pbDst = self.target.as_mut_ptr();
        header.cbDstLength = self.target.len() as u32;
        // SAFETY: les deux tampons vivent jusqu'a `acmStreamUnprepareHeader`, avec les longueurs donnees.
        let code = unsafe { acmStreamPrepareHeader(self.stream, &mut header, 0) };
        check(code, "acmStreamPrepareHeader")?;
        header.cbSrcLength = bytes as u32;
        let flags = ACM_STREAMCONVERTF_BLOCKALIGN | if first { ACM_STREAMCONVERTF_START } else { 0 };
        // SAFETY: en-tete prepare ; `bytes` ne depasse pas le tampon source.
        let code = unsafe { acmStreamConvert(self.stream, &mut header, flags) };
        let converted = check(code, "acmStreamConvert");
        let used = (header.cbSrcLengthUsed as usize, header.cbDstLengthUsed as usize);
        // ACM exige ici les longueurs de la preparation.
        header.cbSrcLength = self.source.len() as u32;
        header.cbDstLength = self.target.len() as u32;
        // SAFETY: rend l'en-tete prepare plus haut.
        let code = unsafe { acmStreamUnprepareHeader(self.stream, &mut header, 0) };
        let released = check(code, "acmStreamUnprepareHeader");
        converted.and(released)?;
        Ok((used.0.min(self.source.len()), used.1.min(self.target.len())))
    }
}

impl Drop for AcmStream {
    fn drop(&mut self) {
        // SAFETY: flux ouvert par `open`, ferme ici seulement. Rien a faire d'un echec.
        unsafe { acmStreamClose(self.stream, 0) };
    }
}
