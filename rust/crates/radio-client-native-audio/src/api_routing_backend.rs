use std::sync::Arc;

use radio_audio::{AudioApi, AudioBackend, AudioDeviceInfo, AudioError, AudioOutput, AudioOutputSettings, AudioRenderCallback};

/// Liste les peripheriques d'une route.
pub type DeviceSource = Box<dyn Fn() -> Result<Vec<AudioDeviceInfo>, AudioError> + Send + Sync>;

struct ApiRoute {
    api: AudioApi,
    backend: Arc<dyn AudioBackend>,
    /// `None` : ceux de l'enumeration du backend, filtres sur l'API.
    devices: Option<DeviceSource>,
}

/// Backend composite : chaque ouverture va au backend de son [`AudioOutputSettings::api`] (par exemple ASIO vers `radio-client-audio` sous
/// Windows), tout le reste au backend principal (miniaudio). L'enumeration reunit les peripheriques du principal et, pour chaque route, ceux
/// de son API ; une route qui echoue a enumerer n'efface pas les autres.
pub struct ApiRoutingBackend {
    primary: Arc<dyn AudioBackend>,
    routes: Vec<ApiRoute>,
    name: String,
}

impl ApiRoutingBackend {
    pub fn new(primary: Arc<dyn AudioBackend>) -> Self {
        let name = primary.name().to_owned();
        ApiRoutingBackend {
            primary,
            routes: Vec::new(),
            name,
        }
    }

    /// Confie `api` a `backend`. `devices` : ses peripheriques (par defaut ceux de son enumeration, filtres sur l'API). A la composition.
    pub fn route(mut self, api: AudioApi, backend: Arc<dyn AudioBackend>, devices: Option<DeviceSource>) -> Self {
        self.routes.retain(|r| r.api != api);
        self.routes.push(ApiRoute { api, backend, devices });
        let routes = self.routes.iter().map(|r| format!(" + {:?} : {}", r.api, r.backend.name()));
        self.name = std::iter::once(self.primary.name().to_owned()).chain(routes).collect();
        self
    }

    pub fn primary(&self) -> &Arc<dyn AudioBackend> {
        &self.primary
    }

    /// Backend qui ouvre `api`.
    pub fn backend_for(&self, api: AudioApi) -> &Arc<dyn AudioBackend> {
        self.routes.iter().find(|r| r.api == api).map_or(&self.primary, |r| &r.backend)
    }
}

impl AudioBackend for ApiRoutingBackend {
    fn name(&self) -> &str {
        &self.name
    }

    fn enumerate_output_devices(&self) -> Vec<AudioDeviceInfo> {
        // Pilote principal indisponible : il ne liste rien, les routes restent proposees.
        let mut list = self.primary.enumerate_output_devices();
        list.retain(|d| self.routes.iter().all(|r| r.api != d.api));
        for route in &self.routes {
            list.extend(match &route.devices {
                Some(devices) => devices().unwrap_or_default(), // pilote de la route absent (aucun ASIO installe...)
                None => {
                    let mut own = route.backend.enumerate_output_devices();
                    own.retain(|d| d.api == route.api);
                    own
                }
            });
        }
        list
    }

    fn open_output(
        &self,
        settings: &AudioOutputSettings,
        callback: Arc<dyn AudioRenderCallback>,
    ) -> Result<Arc<dyn AudioOutput>, AudioError> {
        self.backend_for(settings.api).open_output(settings, callback)
    }
}
