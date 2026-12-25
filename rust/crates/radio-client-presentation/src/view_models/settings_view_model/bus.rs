use std::{
    fmt,
    rc::{Rc, Weak},
};

use radio_audio::AudioApi;
use radio_client_core::{audio_api_policy, client_config::AudioBusConfig, settings::BusKind};
use radio_ui::{
    bindable,
    model::{Command, Observable},
};

use super::options::{AudioApiOption, ChannelOption, DeviceOption};
use crate::settings::SettingsApplier;

/// Reglages d'un bus de sortie, edites dans la section Audio.
pub struct BusSettingsViewModel {
    applier: Rc<dyn SettingsApplier>,
    pub kind: BusKind,
    pub label: &'static str,
    pub hint: &'static str,
    pub devices: Vec<Rc<DeviceOption>>,
    /// Ce poste tient l'antenne : la sortie ne se change pas maintenant.
    pub is_locked: bool,
    pub device: Observable<Rc<DeviceOption>>,
    pub api: Observable<AudioApi>,
    pub latency_ms: Observable<i32>,
    /// Premier canal de la sortie (0 = canaux 1-2), pour les peripheriques multicanaux.
    pub channel_offset: Observable<i32>,
    pub channel_options: Observable<Vec<Rc<ChannelOption>>>,
    pub test_status: Observable<String>,
    pub test_command: Command,
}

bindable!(BusSettingsViewModel {
    label, hint, devices, is_locked, device, latency_ms, channel_offset, fn channel_options, test_status, test_command,
    fn selected_api_option = set_selected_api_option, fn selected_channel_option = set_selected_channel_option,
});

impl fmt::Debug for BusSettingsViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BusSettingsViewModel({:?}, {:?})", self.kind, self.device.get())
    }
}

impl BusSettingsViewModel {
    pub(super) fn new(
        kind: BusKind,
        label: &'static str,
        hint: &'static str,
        source: &AudioBusConfig,
        devices: Vec<Rc<DeviceOption>>,
        applier: Rc<dyn SettingsApplier>,
    ) -> Rc<Self> {
        let device = devices
            .iter()
            .find(|device| device.id == source.device_id)
            .unwrap_or(&devices[0])
            .clone();
        let offset = source.channel_offset.max(0);
        let mut channels = ChannelOption::list(device.channels);
        // Reglage hors de la liste (peripherique qui a perdu des canaux, fichier edite a la main) : garde et montre tel quel.
        if channels.iter().all(|option| option.offset != offset) {
            channels.push(ChannelOption::new(offset, " (hors du périphérique)"));
        }
        let bus = Rc::new_cyclic(|this: &Weak<Self>| Self {
            is_locked: matches!(kind, BusKind::Air | BusKind::AirB) && applier.is_air_held(),
            applier,
            kind,
            label,
            hint,
            devices,
            device: Observable::new(device),
            api: Observable::new(audio_api_policy::resolve(&source.api)),
            latency_ms: Observable::new(source.latency_ms),
            channel_offset: Observable::new(offset),
            channel_options: Observable::new(channels),
            test_status: Observable::default(),
            test_command: Command::future(this, |bus: Rc<Self>| async move { bus.test().await }),
        });
        bus.device.changed(&Rc::downgrade(&bus), Self::on_device_changed);
        bus
    }

    pub fn channel_options(&self) -> Vec<Rc<ChannelOption>> {
        self.channel_options.get()
    }

    /// Paire choisie dans la liste, liee a `channel_offset`.
    pub fn selected_channel_option(&self) -> Option<Rc<ChannelOption>> {
        let offset = self.channel_offset.get();
        self.channel_options
            .with(|options| options.iter().find(|option| option.offset == offset).or(options.first()).cloned())
    }

    pub fn set_selected_channel_option(&self, option: Option<Rc<ChannelOption>>) {
        if let Some(option) = option {
            self.channel_offset.set(option.offset);
        }
    }

    /// Pilote choisi dans la liste ecrite en francais, lie a `api`.
    pub fn selected_api_option(&self) -> Option<Rc<AudioApiOption>> {
        let (options, api) = (AudioApiOption::all(), self.api.get());
        options.iter().find(|option| option.api == api).or(options.first()).cloned()
    }

    pub fn set_selected_api_option(&self, option: Option<Rc<AudioApiOption>>) {
        if let Some(option) = option {
            self.api.set(option.api);
        }
    }

    fn on_device_changed(&self, device: &Rc<DeviceOption>) {
        // Autre peripherique : ses paires de canaux ; une paire qu'il n'a pas revient a 1-2.
        let channels = ChannelOption::list(device.channels);
        let offset = self.channel_offset.get();
        let has_pair = channels.iter().any(|option| option.offset == offset);
        self.channel_options.set(channels);
        if !has_pair {
            self.channel_offset.set(0);
        }
        // Un pilote ASIO impose son API ; en revenir revient au partage. Sous macOS, Core Audio seul.
        if audio_api_policy::IS_MACOS {
            return;
        }
        let is_asio = device.id.as_deref().and_then(|id| id.get(..5));
        if is_asio.is_some_and(|prefix| prefix.eq_ignore_ascii_case("asio:")) {
            self.api.set(AudioApi::Asio);
        } else if self.api.get() == AudioApi::Asio {
            self.api.set(AudioApi::WasapiShared);
        }
    }

    pub fn to_config(&self) -> AudioBusConfig {
        AudioBusConfig {
            device_id: self.device.with(|device| device.id.clone()),
            api: audio_api_policy::name(self.api.get()).to_owned(),
            latency_ms: self.latency_ms.get(),
            channel_offset: self.channel_offset.get(),
        }
    }

    async fn test(&self) {
        self.test_status.set("Bip…");
        let refused = self.applier.test_bus(self.kind, self.to_config()).await;
        self.test_status.set(match refused {
            None => "OK : bip entendu ?".to_owned(),
            Some(reason) => format!("Échec : {reason}"),
        });
    }
}
