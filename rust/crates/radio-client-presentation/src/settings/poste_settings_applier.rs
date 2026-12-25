use std::rc::Rc;

use indexmap::IndexMap;
use radio_audio::{AudioDeviceInfo, recording::AudioInputDeviceInfo};
use radio_client_core::{
    client_config::{AudioBusConfig, ClientConfig},
    settings::{AudioDeviceCatalog, BusKind, SettingsApplyResult},
};

use crate::{
    abstractions::Answer,
    services::answered,
    shortcuts::shortcut_catalog::{self as catalog, Gestures},
};

/// Sorties audio du poste vues par les Paramètres. Sans elles, tout s'applique au prochain lancement. Rien ici ne fait attendre le fil de l'interface.
pub trait PosteAudioOutputs {
    /// Aucune carte son ouverte (horloge logicielle) : rien ne s'entend, un changement de sortie attend le prochain lancement.
    fn is_software(&self) -> bool;

    /// Rouvre le bus (PFL, cartwall) sur la sortie donnee et rend le nom du peripherique ouvert. En cas d'echec, l'ancienne sortie est rouverte.
    fn reopen(&self, bus: BusKind, settings: AudioBusConfig) -> Answer<Result<String, String>>;

    /// Bip court sur le bus avec la sortie donnee, ouverte le temps du test si elle differe ; `None` si tout va bien, sinon la raison.
    fn test(&self, bus: BusKind, settings: AudioBusConfig) -> Answer<Option<String>>;
}

/// Aucun peripherique enumere : les listes ne proposent que « par défaut ».
#[derive(Debug, Clone, Copy, Default)]
pub struct NoAudioDevices;

impl AudioDeviceCatalog for NoAudioDevices {
    fn outputs(&self) -> Vec<AudioDeviceInfo> {
        Vec::new()
    }

    fn inputs(&self) -> Vec<AudioInputDeviceInfo> {
        Vec::new()
    }
}

/// Applique des reglages au poste en marche, depuis le fil de l'interface.
pub trait SettingsApplier {
    /// Ce poste tient l'antenne en studio local : la sortie antenne ne se touche pas.
    fn is_air_held(&self) -> bool;

    fn apply(&self, previous: ClientConfig, next: ClientConfig) -> Answer<SettingsApplyResult>;

    /// Bip court sur le bus ; `None` si tout va bien, sinon la raison.
    fn test_bus(&self, bus: BusKind, settings: AudioBusConfig) -> Answer<Option<String>>;
}

/// Applique les reglages au micro a l'antenne et rend la phrase a ajouter.
pub type LiveMicChange = Rc<dyn Fn(&ClientConfig) -> Answer<Option<String>>>;

/// Ce que les Paramètres changent a chaud. PFL et cartwall se rouvrent quand une carte son est ouverte ; l'antenne jamais quand ce poste la tient (refus ecrit),
/// sinon a la prochaine ouverture du studio local ; micro et traitement de la voix a la prochaine prise, et tout de suite pour le micro a l'antenne ; raccourcis
/// et animations tout de suite ; serveur et nom du poste a la prochaine connexion.
#[derive(Clone)]
pub struct PosteSettingsApplier {
    pub air_held: Rc<dyn Fn() -> bool>,
    pub outputs: Option<Rc<dyn PosteAudioOutputs>>,
    pub apply_shortcuts: Rc<dyn Fn(&Gestures)>,
    pub voice_changed: Rc<dyn Fn()>,
    /// Vrai : toujours reduire les animations.
    pub apply_motion: Rc<dyn Fn(bool)>,
    /// Rend `None` si la session n'a ouvert aucun micro.
    pub live_mic_changed: LiveMicChange,
}

impl PosteSettingsApplier {
    pub fn new(air_held: impl Fn() -> bool + 'static) -> Self {
        Self {
            air_held: Rc::new(air_held),
            outputs: None,
            apply_shortcuts: Rc::new(|_| {}),
            voice_changed: Rc::new(|| {}),
            apply_motion: Rc::new(|_| {}),
            live_mic_changed: Rc::new(|_| answered(None)),
        }
    }

    async fn apply_all(self, previous: ClientConfig, next: ClientConfig) -> SettingsApplyResult {
        let mut result = SettingsApplyResult::success(Vec::<String>::new());
        if !previous.air.same_as(&next.air) {
            if (self.air_held)() {
                return SettingsApplyResult {
                    ok: false,
                    ..SettingsApplyResult::success([
                        "Ce poste tient l'antenne : rendez la main au serveur avant de changer la sortie antenne.",
                    ])
                };
            }
            say(&mut result, "Antenne : prise en compte à la prochaine ouverture du studio local");
        }
        let has_same_player_b = match (&previous.air_b, &next.air_b) {
            (Some(before), Some(after)) => before.same_as(after),
            (before, after) => before.is_none() && after.is_none(),
        };
        if !has_same_player_b {
            result.restart_required = true;
            say(
                &mut result,
                if next.air_b.is_none() {
                    "Player B : de nouveau sur la carte du player A au prochain lancement"
                } else {
                    "Player B : carte son dédiée prise en compte au prochain lancement"
                },
            );
        }
        let buses = [
            (BusKind::Pfl, &previous.pfl, &next.pfl),
            (BusKind::Cartwall, &previous.cartwall, &next.cartwall),
        ];
        for (bus, _, after) in buses.into_iter().filter(|(_, before, after)| !before.same_as(after)) {
            let label = label(bus);
            let Some(outputs) = self.outputs.as_ref().filter(|outputs| !outputs.is_software()) else {
                result.restart_required = true;
                say(&mut result, format!("{label} : prise en compte au prochain lancement"));
                continue;
            };
            match outputs.reopen(bus, after.clone()).await {
                Ok(device) => say(&mut result, format!("{label} : sortie rouverte sur « {device} »")),
                Err(reason) => {
                    result.restart_required = true;
                    say(
                        &mut result,
                        format!("{label} : impossible à chaud ({reason}) ; prise en compte au prochain lancement"),
                    );
                }
            }
        }
        if !previous.voice_tracking.same_as(&next.voice_tracking) || !previous.microphone.same_as(&next.microphone) {
            (self.voice_changed)();
            say(&mut result, "Micro et traitement de la voix : pris en compte à la prochaine prise");
            let on_air = (self.live_mic_changed)(&next).await;
            say(
                &mut result,
                on_air.unwrap_or_else(|| "Micro à l'antenne : pris en compte à la prochaine ouverture du studio local".to_owned()),
            );
        }
        if !has_same_shortcuts(&previous.shortcuts, &next.shortcuts) {
            (self.apply_shortcuts)(&catalog::resolve(Some(&next.shortcuts)));
            say(&mut result, "Raccourcis appliqués");
        }
        if previous.reduce_motion != next.reduce_motion {
            (self.apply_motion)(next.reduce_motion);
            say(
                &mut result,
                if next.reduce_motion {
                    "Animations réduites"
                } else {
                    "Animations : selon le système"
                },
            );
        }
        if previous.server_url != next.server_url || previous.client_name != next.client_name || previous.air_mode != next.air_mode {
            say(&mut result, "Serveur et nom du poste : à la prochaine connexion");
        }
        result
    }
}

impl std::fmt::Debug for PosteSettingsApplier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PosteSettingsApplier")
    }
}

impl SettingsApplier for PosteSettingsApplier {
    fn is_air_held(&self) -> bool {
        (self.air_held)()
    }

    fn apply(&self, previous: ClientConfig, next: ClientConfig) -> Answer<SettingsApplyResult> {
        Box::pin(self.clone().apply_all(previous, next))
    }

    fn test_bus(&self, bus: BusKind, settings: AudioBusConfig) -> Answer<Option<String>> {
        let refused = |reason: &str| answered(Some(reason.to_owned()));
        if matches!(bus, BusKind::Air | BusKind::AirB) {
            return refused(if self.is_air_held() {
                "ce poste tient l'antenne : pas de bip à l'antenne"
            } else {
                "bus d'antenne ouvert seulement en studio local : testez-le depuis le studio local"
            });
        }
        match &self.outputs {
            None => refused("aucune sortie audio pilotable dans ce poste"),
            Some(outputs) if outputs.is_software() => refused(
                "audio logiciel : aucune carte son ouverte sur ce poste, rien ne s'entend (vérifiez la sortie choisie, puis relancez le poste)",
            ),
            Some(outputs) => outputs.test(bus, settings),
        }
    }
}

fn say(result: &mut SettingsApplyResult, message: impl Into<String>) {
    result.messages.push(message.into());
}

fn label(bus: BusKind) -> &'static str {
    match bus {
        BusKind::Air => "Antenne (player A)",
        BusKind::AirB => "Player B",
        BusKind::Pfl => "Pré-écoute (PFL)",
        BusKind::Cartwall => "Cartoucheur",
    }
}

fn has_same_shortcuts(a: &IndexMap<String, String>, b: &IndexMap<String, String>) -> bool {
    let b = catalog::resolve(Some(b));
    catalog::resolve(Some(a))
        .iter()
        .all(|(key, gesture)| b.get(key).is_some_and(|other| catalog::same_gesture(gesture, other)))
}
