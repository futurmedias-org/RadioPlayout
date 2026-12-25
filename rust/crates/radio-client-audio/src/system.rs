//! Ce que Windows fournit, et son absence ailleurs.

#[cfg(windows)]
pub(crate) use crate::windows::{asio_driver_names, boost_audio_thread, codecs, device_enumerator, open_asio_driver, open_media_file};

#[cfg(not(windows))]
pub(crate) use elsewhere::{asio_driver_names, boost_audio_thread, codecs, device_enumerator, open_asio_driver, open_media_file};

#[cfg(not(windows))]
mod elsewhere {
    use std::sync::Arc;

    use radio_audio::AudioError;

    use crate::naudio::asio::AsioDriver;
    use crate::naudio::core_audio::{DataFlow, DeviceEnumerator, DeviceError, Endpoint};
    use crate::naudio::wave_format::WaveFormat;
    use crate::naudio::wave_format_conversion::{Codec, CodecManager};
    use crate::naudio::wave_stream::WaveStream;

    struct NoWindows;

    const WASAPI: &str = "WASAPI n'existe que sous Windows.";

    impl DeviceEnumerator for NoWindows {
        fn default_endpoint(&self, _flow: DataFlow) -> Result<Arc<dyn Endpoint>, DeviceError> {
            Err(DeviceError::new(WASAPI))
        }

        fn active_endpoints(&self, _flow: DataFlow) -> Result<Vec<Arc<dyn Endpoint>>, DeviceError> {
            Err(DeviceError::new(WASAPI))
        }
    }

    impl CodecManager for NoWindows {
        fn suggest_pcm(&self, _compressed: &WaveFormat) -> Result<WaveFormat, AudioError> {
            Err(AudioError::NotSupported(
                "Les WAV compressés ne se lisent que sous Windows.".to_owned(),
            ))
        }

        fn open(&self, source: &WaveFormat, _target: &WaveFormat, _source_bytes: usize) -> Result<Box<dyn Codec>, AudioError> {
            self.suggest_pcm(source).map(|_| unreachable!())
        }
    }

    pub(crate) fn device_enumerator() -> Arc<dyn DeviceEnumerator> {
        Arc::new(NoWindows)
    }

    pub(crate) fn codecs() -> &'static dyn CodecManager {
        &NoWindows
    }

    pub(crate) fn asio_driver_names() -> Result<Vec<String>, AudioError> {
        Err(AudioError::NotSupported("ASIO n'existe que sous Windows.".to_owned()))
    }

    pub(crate) fn open_asio_driver(_name: &str) -> Result<AsioDriver, AudioError> {
        Err(AudioError::NotSupported("ASIO n'existe que sous Windows.".to_owned()))
    }

    pub(crate) fn open_media_file(_path: &str) -> Result<Box<dyn WaveStream>, AudioError> {
        Err(AudioError::NotSupported("Media Foundation n'existe que sous Windows.".to_owned()))
    }

    pub(crate) fn boost_audio_thread() {}
}
