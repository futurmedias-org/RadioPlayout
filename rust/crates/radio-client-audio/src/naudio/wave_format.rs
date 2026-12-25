//! `WAVEFORMATEX` et `WAVEFORMATEXTENSIBLE`, et les conversions entre le float du moteur et les entiers des cartes.

pub(crate) const PCM: u16 = 1;
pub(crate) const IEEE_FLOAT: u16 = 3;
pub(crate) const G723: u16 = 0x14;
pub(crate) const EXTENSIBLE: u16 = 0xFFFE;

/// Taille de `WAVEFORMATEX`, sans ce qui suit.
#[cfg(any(windows, test))]
pub(crate) const HEADER_BYTES: usize = 18;
/// Ce qui suit dans `WAVEFORMATEXTENSIBLE` : bits utiles, masque de canaux, sous-format.
const EXTENSIBLE_BYTES: u16 = 22;

/// Sous-formats `KSDATAFORMAT_SUBTYPE_*`, dans l'ordre des octets en memoire. Seuls les deux premiers octets different.
const SUBTYPE_TAIL: [u8; 14] = [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71];

fn subtype(tag: u16) -> [u8; 16] {
    let mut guid = [0; 16];
    guid[..2].copy_from_slice(&tag.to_le_bytes());
    guid[2..].copy_from_slice(&SUBTYPE_TAIL);
    guid
}

/// Format d'un flux, avec les octets que son codage ajoute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WaveFormat {
    pub tag: u16,
    pub channels: u16,
    pub sample_rate: u32,
    pub average_bytes_per_second: u32,
    pub block_align: u16,
    pub bits_per_sample: u16,
    pub extra: Vec<u8>,
}

impl WaveFormat {
    /// PCM entier.
    pub fn pcm(sample_rate: u32, bits: u16, channels: u16) -> Self {
        let block_align = channels.wrapping_mul(bits / 8);
        WaveFormat {
            tag: PCM,
            channels,
            sample_rate,
            average_bytes_per_second: sample_rate.wrapping_mul(block_align.into()),
            block_align,
            bits_per_sample: bits,
            extra: Vec::new(),
        }
    }

    pub fn ieee_float(sample_rate: u32, channels: u16) -> Self {
        WaveFormat {
            tag: IEEE_FLOAT,
            ..WaveFormat::pcm(sample_rate, 32, channels)
        }
    }

    /// `WAVEFORMATEXTENSIBLE` : float en 32 bits, PCM sinon ; les premiers haut-parleurs dans l'ordre.
    pub fn extensible(sample_rate: u32, bits: u16, channels: u16) -> Self {
        let mask = (0..channels).fold(0u32, |mask, n| mask | 1u32.wrapping_shl(n.into()));
        let mut extra = Vec::with_capacity(EXTENSIBLE_BYTES.into());
        extra.extend_from_slice(&bits.to_le_bytes());
        extra.extend_from_slice(&mask.to_le_bytes());
        extra.extend_from_slice(&subtype(if bits == 32 { IEEE_FLOAT } else { PCM }));
        WaveFormat {
            tag: EXTENSIBLE,
            extra,
            ..WaveFormat::pcm(sample_rate, bits, channels)
        }
    }

    fn sub_format(&self) -> Option<&[u8]> {
        (self.tag == EXTENSIBLE).then(|| self.extra.get(6..22)).flatten()
    }

    /// Le format simple equivalent a un `WAVEFORMATEXTENSIBLE` (float 32 bits ou PCM) ; les autres sont rendus tels quels.
    pub fn to_standard(&self) -> WaveFormat {
        if self.bits_per_sample == 32 && self.sub_format() == Some(&subtype(IEEE_FLOAT)) {
            WaveFormat::ieee_float(self.sample_rate, self.channels)
        } else if self.sub_format() == Some(&subtype(PCM)) {
            WaveFormat::pcm(self.sample_rate, self.bits_per_sample, self.channels)
        } else {
            self.clone()
        }
    }

    pub fn is_float(&self) -> bool {
        self.tag == IEEE_FLOAT || self.sub_format() == Some(&subtype(IEEE_FLOAT))
    }

    /// Octets d'une frame, d'apres les bits (et non `block_align`).
    pub fn bytes_per_frame(&self) -> usize {
        usize::from(self.channels) * usize::from(self.bits_per_sample) / 8
    }

    /// Nom du codage dans les messages (`WaveFormatEncoding`).
    pub fn encoding_name(&self) -> String {
        match self.tag {
            PCM => "Pcm".to_owned(),
            IEEE_FLOAT => "IeeeFloat".to_owned(),
            EXTENSIBLE => "Extensible".to_owned(),
            tag => tag.to_string(),
        }
    }

    #[cfg(any(windows, test))]
    /// Disposition en memoire attendue par Windows (`cbSize` suivi de ses octets).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(HEADER_BYTES + self.extra.len());
        bytes.extend_from_slice(&self.tag.to_le_bytes());
        bytes.extend_from_slice(&self.channels.to_le_bytes());
        bytes.extend_from_slice(&self.sample_rate.to_le_bytes());
        bytes.extend_from_slice(&self.average_bytes_per_second.to_le_bytes());
        bytes.extend_from_slice(&self.block_align.to_le_bytes());
        bytes.extend_from_slice(&self.bits_per_sample.to_le_bytes());
        bytes.extend_from_slice(&(self.extra.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&self.extra);
        bytes
    }

    /// Relit cette disposition ; `extra` : ce que `cbSize` annonce, moins ce qui manque.
    #[cfg(any(windows, test))]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut format = WaveFormat::from_header(bytes.first_chunk()?);
        let size = u16::from_le_bytes(*bytes.get(16..)?.first_chunk()?);
        let extra = &bytes[HEADER_BYTES..];
        format.extra = extra[..extra.len().min(size.into())].to_vec();
        Some(format)
    }

    /// Lit les 16 octets communs a tous les formats ; `extra` reste a remplir.
    pub fn from_header(bytes: &[u8; 16]) -> Self {
        let short = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let long = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
        WaveFormat {
            tag: short(0),
            channels: short(2),
            sample_rate: long(4),
            average_bytes_per_second: long(8),
            block_align: short(12),
            bits_per_sample: short(14),
            extra: Vec::new(),
        }
    }
}

/// Codage des echantillons sur un peripherique.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SampleKind {
    Float32,
    Int32,
    Int24,
    Int16,
}

impl SampleKind {
    /// Codage d'un format dont la taille est l'une de celles gerees ; `None` sinon.
    pub fn of(format: &WaveFormat) -> Option<Self> {
        match format.bits_per_sample {
            _ if format.is_float() => Some(SampleKind::Float32),
            32 => Some(SampleKind::Int32),
            24 => Some(SampleKind::Int24),
            16 => Some(SampleKind::Int16),
            _ => None,
        }
    }

    pub fn bytes(self) -> usize {
        match self {
            SampleKind::Float32 | SampleKind::Int32 => 4,
            SampleKind::Int24 => 3,
            SampleKind::Int16 => 2,
        }
    }
}

/// Float du moteur vers les octets du peripherique, borne a la pleine echelle. Un NaN donne le silence dans les formats entiers (en C#, une
/// impulsion a la pleine echelle negative en 32 bits). Sans allocation (thread audio).
pub(crate) fn encode(kind: SampleKind, source: &[f32], target: &mut [u8]) {
    let integer = |v: &f32, scale: f32| ((v.clamp(-1.0, 1.0) * scale) as i32).to_le_bytes();
    let samples = source.iter().zip(target.chunks_exact_mut(kind.bytes()));
    match kind {
        SampleKind::Float32 => samples.for_each(|(v, out)| out.copy_from_slice(&v.to_le_bytes())),
        SampleKind::Int32 => samples.for_each(|(v, out)| out.copy_from_slice(&integer(v, 2147483520.0))),
        SampleKind::Int24 => samples.for_each(|(v, out)| out.copy_from_slice(&integer(v, 8388607.0)[..3])),
        SampleKind::Int16 => samples.for_each(|(v, out)| out.copy_from_slice(&integer(v, 32767.0)[..2])),
    }
}

/// Octets du peripherique vers le float du moteur. Sans allocation (thread de capture).
pub(crate) fn decode(kind: SampleKind, source: &[u8], target: &mut [f32]) {
    let samples = target.iter_mut().zip(source.chunks_exact(kind.bytes()));
    match kind {
        SampleKind::Float32 => samples.for_each(|(out, b)| *out = f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        SampleKind::Int32 => samples.for_each(|(out, b)| *out = i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2147483648.0),
        SampleKind::Int24 => samples.for_each(|(out, b)| *out = i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2147483648.0),
        SampleKind::Int16 => samples.for_each(|(out, b)| *out = f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0),
    }
}
