//! Ce que les listes des Paramètres proposent, ecrit en francais.

use std::rc::Rc;

use radio_audio::{AudioApi, AudioDeviceInfo, recording::AudioInputDeviceInfo, recording::InputChannelMap};
use radio_client_core::{audio_api_policy, settings::AudioDeviceCatalog};
use radio_ui::bindable;

use crate::services::wording;

/// Les peripheriques du poste a un moment donne. Leur enumeration interroge les pilotes : elle se fait hors du fil de l'interface.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioDevices {
    pub outputs: Vec<AudioDeviceInfo>,
    pub inputs: Vec<AudioInputDeviceInfo>,
}

impl AudioDevices {
    pub fn of(catalog: &dyn AudioDeviceCatalog) -> Self {
        Self {
            outputs: catalog.outputs(),
            inputs: catalog.inputs(),
        }
    }
}

/// Un peripherique proposable : sans identifiant, celui par defaut ; `present` : vu par le systeme en ce moment ; `channels` : 0 = inconnu (pilote ASIO,
/// peripherique absent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceOption {
    pub id: Option<String>,
    pub name: String,
    pub present: bool,
    pub channels: usize,
    pub is_default: bool,
}

bindable!(record DeviceOption { id, name, present, channels, is_default, fn label });

impl DeviceOption {
    pub fn label(&self) -> String {
        if self.present {
            self.name.clone()
        } else {
            format!("{} (absent)", self.name)
        }
    }

    fn known(id: Option<&str>, name: impl Into<String>) -> Self {
        Self {
            id: id.map(str::to_owned),
            name: name.into(),
            present: true,
            channels: 0,
            is_default: false,
        }
    }

    /// Option « pas de carte dediee » du player B : identifiant hors de tout peripherique reel.
    pub fn same_as_player_a() -> Rc<Self> {
        Rc::new(Self::known(Some(SAME_AS_PLAYER_A), "Comme le player A (un seul bus antenne)"))
    }

    /// Sorties du poste, une fois chacune, et celles des reglages qui manquent.
    pub(super) fn outputs(found: &[AudioDeviceInfo], used: &[Option<&str>]) -> Vec<Rc<Self>> {
        let mut options = vec![Self::known(None, "Périphérique par défaut du système")];
        for device in found {
            // Le partage et l'exclusif sont le meme peripherique.
            if options.iter().any(|option| option.id.as_ref() == Some(&device.id)) {
                continue;
            }
            let name = if device.api == AudioApi::Asio {
                format!("{} (ASIO)", device.name)
            } else {
                let channels = if device.channels > 2 {
                    format!(" · {} canaux", device.channels)
                } else {
                    String::new()
                };
                format!("{}{channels}{}", device.name, default_mark(device.is_default))
            };
            options.push(Self {
                channels: device.channels,
                ..Self::known(Some(&device.id), name)
            });
        }
        Self::with_missing(options, used)
    }

    pub(super) fn inputs(found: &[AudioInputDeviceInfo], used: Option<&str>) -> Vec<Rc<Self>> {
        let mut options = vec![Self::known(None, "Micro par défaut du système")];
        options.extend(found.iter().map(|device| {
            let (name, channels, rate) = (&device.name, device.channels, device.sample_rate);
            Self {
                channels,
                is_default: device.is_default,
                ..Self::known(
                    Some(&device.id),
                    format!("{name} · {channels} canaux, {rate} Hz{}", default_mark(device.is_default)),
                )
            }
        }));
        Self::with_missing(options, &[used])
    }

    /// Un reglage dont le peripherique manque reste visible.
    fn with_missing(mut options: Vec<Self>, used: &[Option<&str>]) -> Vec<Rc<Self>> {
        for id in used.iter().copied().flatten() {
            if !options.iter().any(|option| option.id.as_deref() == Some(id)) {
                options.push(Self {
                    present: false,
                    ..Self::known(Some(id), short_id(id))
                });
            }
        }
        options.into_iter().map(Rc::new).collect()
    }
}

pub(super) const SAME_AS_PLAYER_A: &str = "=A";

fn default_mark(is_default: bool) -> &'static str {
    if is_default { " · défaut" } else { "" }
}

fn short_id(id: &str) -> String {
    let count = id.chars().count();
    if count <= 24 {
        return id.to_owned();
    }
    format!("Périphérique {}", id.chars().skip(count - 12).collect::<String>())
}

/// Une paire de canaux proposee pour une sortie, ecrite comme sur une console ; `offset` : premier canal (0 = « 1-2 »).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelOption {
    pub offset: i32,
    pub label: String,
}

bindable!(record ChannelOption { offset, label });

/// Canaux au-dela desquels on ne propose rien quand leur nombre est inconnu (matrices virtuelles, Dante Virtual Soundcard : 64).
const MAX_UNKNOWN_CHANNELS: usize = 64;

impl ChannelOption {
    pub(super) fn new(offset: i32, note: &str) -> Rc<Self> {
        Rc::new(Self {
            offset,
            label: format!("{}-{}{note}", offset.saturating_add(1), offset.saturating_add(2)),
        })
    }

    /// Toutes les paires consecutives (1-2, 2-3, 3-4…), pour suivre un routage Dante ou une matrice ; canaux inconnus : jusqu'a 64, verifies a l'ouverture.
    pub fn list(channels: usize) -> Vec<Rc<Self>> {
        let count = if channels >= 2 { channels } else { MAX_UNKNOWN_CHANNELS };
        (0..count as i32 - 1).map(|offset| Self::new(offset, "")).collect()
    }
}

/// Canaux lus sur l'entree micro ; `count` : 0 = tous, convertis par le pilote ; 1 = un canal en mono, recopie a gauche et a droite ; 2 = une paire en stereo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputChannelOption {
    pub offset: i32,
    pub count: usize,
    pub label: String,
}

bindable!(record InputChannelOption { offset, count, label });

impl InputChannelOption {
    pub(super) fn new(offset: i32, count: usize, label: String) -> Rc<Self> {
        Rc::new(Self { offset, count, label })
    }

    /// Selections proposees : tous, chaque canal, chaque paire consecutive. Nombre inconnu : deux canaux.
    pub fn list(channels: usize) -> Vec<Rc<Self>> {
        let count = if channels >= 1 { channels.min(MAX_UNKNOWN_CHANNELS) } else { 2 } as i32;
        let mut options = vec![Self::new(0, 0, "Tous les canaux (conversion du pilote)".to_owned())];
        options.extend((0..count).map(|i| Self::new(i, 1, format!("Canal {}", i + 1))));
        options.extend((0..count - 1).map(|i| Self::new(i, 2, format!("{}-{} (stéréo)", i + 1, i + 2))));
        options
    }

    /// Reglage enregistre que l'entree n'a pas : garde et montre tel quel.
    pub(super) fn outside(offset: i32, count: usize) -> Rc<Self> {
        let first = usize::try_from(offset).unwrap_or(0);
        Self::new(
            offset,
            count,
            format!("{} (hors du périphérique)", InputChannelMap::label(first, count)),
        )
    }

    pub fn matches(&self, offset: i32, count: usize) -> bool {
        self.count == count && (count == 0 || self.offset == offset)
    }
}

/// Un pilote audio propose, ecrit en francais (« WASAPI partagé »), jamais la valeur des reglages (regle T1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioApiOption {
    pub api: AudioApi,
    pub label: &'static str,
}

bindable!(record AudioApiOption { label });

impl AudioApiOption {
    /// Pilotes de ce systeme, dans l'ordre de la phrase d'aide.
    pub fn all() -> Vec<Rc<Self>> {
        Self::list(audio_api_policy::IS_MACOS)
    }

    pub fn list(macos: bool) -> Vec<Rc<Self>> {
        let option = |api: &AudioApi| {
            Rc::new(Self {
                api: *api,
                label: wording::audio_api_name(*api),
            })
        };
        audio_api_policy::choices(macos).iter().map(option).collect()
    }
}

/// Un niveau de journal propose ; `value` est celle du fichier de reglages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLevelOption {
    pub value: &'static str,
    pub label: &'static str,
}

bindable!(record LogLevelOption { value, label });

impl LogLevelOption {
    pub fn all() -> [Rc<Self>; 3] {
        [
            ("Information", "Normal : erreurs et événements"),
            ("Warning", "Discret : erreurs et avertissements seulement"),
            ("Debug", "Détaillé : pour un diagnostic (volumineux)"),
        ]
        .map(|(value, label)| Rc::new(Self { value, label }))
    }
}
