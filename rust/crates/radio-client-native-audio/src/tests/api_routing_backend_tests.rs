//! Backend composite du poste Windows : miniaudio pour WASAPI, un backend dedie pour ASIO.

use std::sync::{Arc, Mutex};

use radio_audio::{
    AudioApi, AudioBackend, AudioDeviceInfo, AudioError, AudioFormat, AudioOutput, AudioOutputSettings, AudioRenderCallback,
};

use super::test_support::RenderProbe;
use crate::ApiRoutingBackend;

fn device(id: &str, name: &str, api: AudioApi, is_default: bool) -> AudioDeviceInfo {
    AudioDeviceInfo {
        id: id.to_owned(),
        name: name.to_owned(),
        api,
        is_default,
        channels: 2,
    }
}

fn settings(api: AudioApi, id: Option<&str>) -> AudioOutputSettings {
    AudioOutputSettings {
        api,
        device_id: id.map(str::to_owned),
        format: AudioFormat::STUDIO48,
        latency_ms: 10,
        channel_offset: 0,
    }
}

#[test]
fn each_api_opens_on_its_own_backend_and_devices_are_merged() {
    let wasapi = FakeBackend::new(
        "principal",
        vec![
            device("{ep-1}", "Haut-parleurs", AudioApi::WasapiShared, true),
            device("{ep-1}", "Haut-parleurs", AudioApi::WasapiExclusive, true),
        ],
    );
    let asio = FakeBackend::new("asio", vec![device("asio:Carte", "Carte", AudioApi::Asio, false)]);
    let routing = ApiRoutingBackend::new(wasapi.clone()).route(AudioApi::Asio, asio.clone(), None);

    let apis: Vec<AudioApi> = routing.enumerate_output_devices().iter().map(|d| d.api).collect();
    assert_eq!(apis, [AudioApi::WasapiShared, AudioApi::WasapiExclusive, AudioApi::Asio]);
    routing
        .open_output(&settings(AudioApi::Asio, Some("asio:Carte")), RenderProbe::new())
        .unwrap();
    routing
        .open_output(&settings(AudioApi::WasapiExclusive, Some("{ep-1}")), RenderProbe::new())
        .unwrap();
    routing
        .open_output(&settings(AudioApi::CoreAudio, None), RenderProbe::new())
        .unwrap();
    assert_eq!(*asio.opened.lock().unwrap(), [AudioApi::Asio]);
    assert_eq!(*wasapi.opened.lock().unwrap(), [AudioApi::WasapiExclusive, AudioApi::CoreAudio]);
    assert_eq!(routing.name(), "principal + Asio : asio");
}

#[test]
fn a_route_that_fails_to_enumerate_does_not_hide_the_others() {
    let wasapi = FakeBackend::new("principal", vec![device("{ep-1}", "Haut-parleurs", AudioApi::WasapiShared, true)]);
    let routing = ApiRoutingBackend::new(wasapi).route(
        AudioApi::Asio,
        FakeBackend::new("asio", Vec::new()),
        Some(Box::new(|| Err(AudioError::InvalidOperation("aucun pilote ASIO".to_owned())))),
    );
    let ids: Vec<String> = routing.enumerate_output_devices().into_iter().map(|d| d.id).collect();
    assert_eq!(ids, ["{ep-1}"]);
}

struct FakeBackend {
    name: &'static str,
    devices: Vec<AudioDeviceInfo>,
    opened: Mutex<Vec<AudioApi>>,
}

impl FakeBackend {
    fn new(name: &'static str, devices: Vec<AudioDeviceInfo>) -> Arc<Self> {
        Arc::new(FakeBackend {
            name,
            devices,
            opened: Mutex::default(),
        })
    }
}

impl AudioBackend for FakeBackend {
    fn name(&self) -> &str {
        self.name
    }

    fn enumerate_output_devices(&self) -> Vec<AudioDeviceInfo> {
        self.devices.clone()
    }

    fn open_output(
        &self,
        settings: &AudioOutputSettings,
        _callback: Arc<dyn AudioRenderCallback>,
    ) -> Result<Arc<dyn AudioOutput>, AudioError> {
        self.opened.lock().unwrap().push(settings.api);
        Ok(Arc::new(FakeOutput {
            format: settings.format,
            effective_api: settings.api,
        }))
    }
}

struct FakeOutput {
    format: AudioFormat,
    effective_api: AudioApi,
}

impl AudioOutput for FakeOutput {
    fn format(&self) -> AudioFormat {
        self.format
    }
    fn buffer_frames(&self) -> usize {
        480
    }
    fn effective_api(&self) -> AudioApi {
        self.effective_api
    }
    fn device_name(&self) -> &str {
        "factice"
    }
    fn start(&self) -> Result<(), AudioError> {
        Ok(())
    }
    fn stop(&self) {}
    fn dispose(&self) {}
}
