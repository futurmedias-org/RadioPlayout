//! Pilotes audio du poste selon le système : sous Windows, WASAPI partagé, WASAPI exclusif et ASIO ; sous macOS, Core Audio seulement. Porte de `AudioApiPolicy.cs`.
//!
//! La valeur écrite dans les réglages ([`AudioBusConfig::api`](crate::client_config::AudioBusConfig), « WasapiShared » par défaut) se lit ici : sous macOS, toute valeur (l'ancien défaut « WasapiShared »
//! compris) ouvre Core Audio ; sous Windows, « CoreAudio » (réglages venus d'un Mac) ou une valeur inconnue ouvre WASAPI partagé.

use radio_audio::AudioApi;

pub const IS_MACOS: bool = cfg!(target_os = "macos");

/// Pilote par défaut de ce système : Core Audio sous macOS, WASAPI partagé ailleurs.
pub fn default_api() -> AudioApi {
    default_for(IS_MACOS)
}

pub fn default_for(macos: bool) -> AudioApi {
    if macos { AudioApi::CoreAudio } else { AudioApi::WasapiShared }
}

/// Pilotes proposés dans les Paramètres, dans l'ordre de la phrase d'aide.
pub fn choices(macos: bool) -> &'static [AudioApi] {
    if macos {
        &[AudioApi::CoreAudio]
    } else {
        &[AudioApi::WasapiShared, AudioApi::WasapiExclusive, AudioApi::Asio]
    }
}

/// Pilote réellement ouvert sur ce système pour une valeur des réglages.
pub fn resolve(config_value: &str) -> AudioApi {
    resolve_for(config_value, IS_MACOS)
}

pub fn resolve_for(config_value: &str, macos: bool) -> AudioApi {
    if macos {
        return AudioApi::CoreAudio; // pas d'ASIO ni de mode exclusif sous macOS
    }
    parse(config_value)
        .filter(|api| !matches!(api, AudioApi::Null | AudioApi::CoreAudio))
        .unwrap_or(AudioApi::WasapiShared)
}

/// `Enum.TryParse` puis `Enum.IsDefined` : le nom (casse indifférente) ou le nombre d'un pilote connu.
pub(crate) fn parse(value: &str) -> Option<AudioApi> {
    const NAMES: [(&str, AudioApi); 5] = [
        ("Null", AudioApi::Null),
        ("WasapiShared", AudioApi::WasapiShared),
        ("WasapiExclusive", AudioApi::WasapiExclusive),
        ("Asio", AudioApi::Asio),
        ("CoreAudio", AudioApi::CoreAudio),
    ];
    let value = value.trim();
    match value.parse::<i32>() {
        Ok(number) => NAMES.iter().find(|(_, api)| *api as i32 == number),
        Err(_) => NAMES.iter().find(|(name, _)| name.eq_ignore_ascii_case(value)),
    }
    .map(|(_, api)| *api)
}

/// Nom écrit dans les réglages.
pub fn name(api: AudioApi) -> &'static str {
    match api {
        AudioApi::Null => "Null",
        AudioApi::WasapiShared => "WasapiShared",
        AudioApi::WasapiExclusive => "WasapiExclusive",
        AudioApi::Asio => "Asio",
        AudioApi::CoreAudio => "CoreAudio",
    }
}
