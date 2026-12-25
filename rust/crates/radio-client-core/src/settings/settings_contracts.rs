//! Porte de `Settings/SettingsContracts.cs`.

use async_trait::async_trait;
use radio_audio::AudioDeviceInfo;
use radio_audio::recording::AudioInputDeviceInfo;

use crate::client_config::{AudioBusConfig, ClientConfig};

/// Bus de sortie du poste.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BusKind {
    Air = 0,
    Pfl = 1,
    Cartwall = 2,
    AirB = 3,
}

/// Énumération des périphériques du poste (WASAPI, ASIO, entrées micro). Bouchonnable pour les tests.
pub trait AudioDeviceCatalog: Send + Sync {
    fn outputs(&self) -> Vec<AudioDeviceInfo>;
    fn inputs(&self) -> Vec<AudioInputDeviceInfo>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsApplyResult {
    pub ok: bool,
    pub messages: Vec<String>,
    pub restart_required: bool,
}

impl SettingsApplyResult {
    pub fn success(messages: impl IntoIterator<Item = impl Into<String>>) -> Self {
        SettingsApplyResult {
            ok: true,
            messages: messages.into_iter().map(Into::into).collect(),
            restart_required: false,
        }
    }
}

/// Applique une configuration au poste en marche : réouverture des sorties (PFL, cartwall, antenne si elle n'est pas tenue), traitement micro, raccourcis. Ce qui ne peut pas s'appliquer à chaud
/// est signalé (`restart_required`) sans casser l'antenne.
#[async_trait]
pub trait SettingsApplier: Send + Sync {
    /// Vrai quand ce poste tient l'antenne en studio local : la sortie antenne ne se touche pas.
    fn is_air_held(&self) -> bool;
    async fn apply(&self, previous: &ClientConfig, next: &ClientConfig) -> SettingsApplyResult;
    /// Joue un bip court sur le bus avec les réglages donnés ; `None` si tout va bien, sinon le message d'erreur.
    async fn test_bus(&self, bus: BusKind, settings: &AudioBusConfig) -> Option<String>;
}
