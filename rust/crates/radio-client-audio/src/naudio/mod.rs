//! Ce que le poste utilise de NAudio 2.2.1 (licence MIT), repris a l'identique : negociation, tampons, ordre des appels, messages.
//!
//! La logique ne depend pas de Windows : elle parle aux pilotes par des traits ([`core_audio`]) ou par une table de fonctions ([`asio`]), que
//! les tests remplacent. Les vraies implementations sont dans [`crate::windows`].

pub(crate) mod aiff_file_reader;
pub(crate) mod asio;
pub(crate) mod audio_file_reader;
pub(crate) mod block_align_reduction_stream;
pub(crate) mod core_audio;
#[cfg(any(windows, test))]
pub(crate) mod media_foundation_reader;
pub(crate) mod sample_providers;
pub(crate) mod wasapi_capture;
pub(crate) mod wasapi_out;
pub(crate) mod wave_file_reader;
pub(crate) mod wave_format;
pub(crate) mod wave_format_conversion;
pub(crate) mod wave_stream;
pub(crate) mod wdl_resampler;
