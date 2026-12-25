//! Porte de `ConsoleMessage.cs`.

use radio_contracts::ArgumentError;

use crate::remote::console_framing::{ConsoleFrame, ConsoleFrameReader, console_hex};

/// Message decode du RM2200D (protocole releve sur la capture du 2026-09-24, ADR-0038). La charge utile commence par son type : 0x50 mesureurs (14 octets, ~25/s), 0x47
/// touche (4 octets : identifiant 16 bits, 01 appuyee / 00 relachee), 0xC9 etat d'une tranche (6 octets : fader, etat 16 bits — 0x2000 voie ON, 0x4000 fader ouvert —,
/// drapeaux), 0xC8 valeur d'un fader (6 octets, sens inconnu) ; tout autre type est conserve brut. [`parse`](Self::parse) accepte la trame avec ou sans son prefixe FD
/// LEN.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsoleMessage {
    Meters(ConsoleMeters),
    Key(ConsoleKey),
    FaderState(ConsoleFaderState),
    FaderValue(ConsoleFaderValue),
    /// Type non identifie : la charge utile entiere (type compris) est conservee telle quelle.
    Unknown {
        kind: u8,
        payload: Vec<u8>,
    },
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

/// Deux valeurs de 12 bits dans trois octets « LL LR RR ».
fn pair_at(b: &[u8], at: usize) -> (u16, u16) {
    let (l, m, r) = (u16::from(b[at]), u16::from(b[at + 1]), u16::from(b[at + 2]));
    (l << 4 | m >> 4, (m & 0x0F) << 8 | r)
}

impl ConsoleMessage {
    pub const METERS_TYPE: u8 = 0x50;
    pub const KEY_TYPE: u8 = 0x47;
    pub const FADER_STATE_TYPE: u8 = 0xC9;
    pub const FADER_VALUE_TYPE: u8 = 0xC8;

    pub fn parse_frame(frame: &ConsoleFrame) -> Option<ConsoleMessage> {
        Self::parse(&frame.bytes)
    }

    /// Decode une trame ; `None` si elle est vide. Une trame FD LEN … est reconnue a son prefixe (LEN = longueur du reste).
    pub fn parse(frame: &[u8]) -> Option<ConsoleMessage> {
        let frame = match frame {
            [ConsoleFrameReader::DHD_START, length, payload @ ..] if payload.len() == usize::from(*length) => payload,
            _ => frame,
        };
        let kind = *frame.first()?;
        Some(match kind {
            Self::METERS_TYPE if frame.len() == 14 && frame[1] == 0 && [2, 6, 10].iter().all(|i| frame[*i] == 0x80) => {
                ConsoleMessage::Meters(ConsoleMeters {
                    pairs: [pair_at(frame, 3), pair_at(frame, 7), pair_at(frame, 11)],
                })
            }
            Self::KEY_TYPE if frame.len() == 4 => ConsoleMessage::Key(ConsoleKey {
                id: u16_at(frame, 1),
                pressed: frame[3] != 0,
            }),
            Self::FADER_STATE_TYPE if frame.len() == 6 && frame[1] != 0 => ConsoleMessage::FaderState(ConsoleFaderState {
                fader: frame[1].into(),
                state: u16_at(frame, 2),
                flags: u16_at(frame, 4),
            }),
            Self::FADER_VALUE_TYPE if frame.len() == 6 && frame[1] != 0 => ConsoleMessage::FaderValue(ConsoleFaderValue {
                fader: frame[1].into(),
                value: u16_at(frame, 2),
                extra: u16_at(frame, 4),
            }),
            _ => ConsoleMessage::Unknown {
                kind,
                payload: frame.to_vec(),
            },
        })
    }

    /// Premier octet de la charge utile.
    pub fn kind(&self) -> u8 {
        match self {
            ConsoleMessage::Meters(_) => Self::METERS_TYPE,
            ConsoleMessage::Key(_) => Self::KEY_TYPE,
            ConsoleMessage::FaderState(_) => Self::FADER_STATE_TYPE,
            ConsoleMessage::FaderValue(_) => Self::FADER_VALUE_TYPE,
            ConsoleMessage::Unknown { kind, .. } => *kind,
        }
    }

    /// Phrase francaise pour l'ecran et le journal (« Fader 2 : à l'antenne (ON, ouvert) »).
    pub fn describe(&self) -> String {
        match self {
            ConsoleMessage::Meters(m) => format!("Mesureurs : {}", m.values()),
            ConsoleMessage::Key(k) => format!("{} {}", k.name(), if k.pressed { "appuyée" } else { "relâchée" }),
            ConsoleMessage::FaderState(s) => format!("Fader {} : {}", s.fader, s.state_text()),
            ConsoleMessage::FaderValue(v) => format!("Fader {} : valeur 0x{:03X} (message C8)", v.fader, v.value),
            ConsoleMessage::Unknown { kind, payload } => {
                format!("Message 0x{kind:02X} ({} octets) : {}", payload.len(), console_hex::format(payload))
            }
        }
    }
}

/// Mesureurs (type 0x50) : trois paires gauche / droite sur 12 bits, envoyees en continu (~25 par seconde). Repos 0xBA6 (2982) ; avec du signal, jusqu'a ~0xD2A observe.
/// Echelle inconnue : la valeur brute fait foi, [`percent`](Self::percent) donne une proportion bornee entre [`REST`](Self::REST) (0 %) et [`FULL`](Self::FULL) (100 %).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleMeters {
    /// Les trois paires (gauche, droite), dans l'ordre du message.
    pub pairs: [(u16, u16); 3],
}

impl ConsoleMeters {
    pub const REST: i32 = 0xBA6;
    pub const FULL: i32 = 0xE00;

    /// Proportion 0..100 entre le repos (0xBA6) et 0xE00, bornee.
    pub fn percent(value: i32) -> f64 {
        (f64::from(value - Self::REST) * 100.0 / f64::from(Self::FULL - Self::REST)).clamp(0.0, 100.0)
    }

    /// « BDD/BDD · BA6/BA6 · BA6/BA6 ».
    pub fn values(&self) -> String {
        self.pairs.map(|(l, r)| format!("{l:03X}/{r:03X}")).join(" · ")
    }
}

/// Touche (type 0x47) : identifiant 16 bits et etat (appuyee / relachee). Les tranches de faders portent dix identifiants chacune, quatre tranches par module, 296
/// identifiants par module : la touche ON du fader n vaut 5 + 296·((n−1) div 4) + 10·((n−1) mod 4) (fader 1 → 0x0005, 2 → 0x000F, 5 → 0x012D, 16 → 0x039B). Les autres
/// touches d'une tranche (decalage 0..9 sauf 5) ne sont pas identifiees ; un identifiant hors des tranches est une touche de la section centrale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleKey {
    pub id: u16,
    pub pressed: bool,
}

impl ConsoleKey {
    pub const KEYS_PER_STRIP: i32 = 10;
    pub const IDS_PER_MODULE: i32 = 296;
    pub const STRIPS_PER_MODULE: i32 = 4;
    pub const ON_KEY_OFFSET: i32 = 5;
    pub const FADER_COUNT: i32 = 16;

    /// Numero de fader (1..16) quand la touche appartient a une tranche ; `None` pour la section centrale.
    pub fn fader(&self) -> Option<i32> {
        Self::strip_of(self.id).map(|(fader, _)| fader)
    }

    /// Position de la touche dans sa tranche (0..9 ; 5 = ON) ; `None` pour la section centrale.
    pub fn key_offset(&self) -> Option<i32> {
        Self::strip_of(self.id).map(|(_, offset)| offset)
    }

    pub fn is_on_key(&self) -> bool {
        self.key_offset() == Some(Self::ON_KEY_OFFSET)
    }

    /// Identifiant de la touche ON du fader `fader` (1..16).
    pub fn on_key_id(fader: i32) -> Result<u16, ArgumentError> {
        if !(1..=Self::FADER_COUNT).contains(&fader) {
            return Err(ArgumentError("Fader entre 1 et 16".to_owned()));
        }
        let index = fader - 1;
        let id = Self::ON_KEY_OFFSET
            + Self::IDS_PER_MODULE * (index / Self::STRIPS_PER_MODULE)
            + Self::KEYS_PER_STRIP * (index % Self::STRIPS_PER_MODULE);
        Ok(id as u16)
    }

    /// Tranche (fader 1..16) et decalage (0..9) d'un identifiant de touche ; `None` hors des tranches.
    pub fn strip_of(id: u16) -> Option<(i32, i32)> {
        let (module, rest) = (i32::from(id) / Self::IDS_PER_MODULE, i32::from(id) % Self::IDS_PER_MODULE);
        let (strip, offset) = (rest / Self::KEYS_PER_STRIP, rest % Self::KEYS_PER_STRIP);
        (module < Self::FADER_COUNT / Self::STRIPS_PER_MODULE && strip < Self::STRIPS_PER_MODULE)
            .then_some((module * Self::STRIPS_PER_MODULE + strip + 1, offset))
    }

    /// « Touche ON du fader 2 », « Touche 3 du fader 2 », « Touche 0x0123 ».
    pub fn name(&self) -> String {
        match Self::strip_of(self.id) {
            Some((fader, Self::ON_KEY_OFFSET)) => format!("Touche ON du fader {fader}"),
            Some((fader, offset)) => format!("Touche {offset} du fader {fader}"),
            None => format!("Touche 0x{:04X}", self.id),
        }
    }
}

/// Etat d'une tranche (type 0xC9), envoye a chaque changement : voie ON (bit 0x2000 de l'etat, la touche ON est allumee) et fader ouvert (bit 0x4000, signal a
/// l'antenne ; toujours vu avec 0x2000). Les 12 bits bas de l'etat et les drapeaux sont une configuration constante par fader (0x028 / 0x000C sur la plupart).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleFaderState {
    pub fader: i32,
    pub state: u16,
    pub flags: u16,
}

impl ConsoleFaderState {
    pub const ON_BIT: u16 = 0x2000;
    pub const ON_AIR_BIT: u16 = 0x4000;

    /// La voie est ON (touche ON allumee), fader ouvert ou non.
    pub fn is_on(&self) -> bool {
        self.state & Self::ON_BIT != 0
    }

    /// Fader ouvert et voie ON : le signal est a l'antenne.
    pub fn is_on_air(&self) -> bool {
        self.state & Self::ON_AIR_BIT != 0
    }

    /// « à l'antenne (ON, ouvert) », « ON, fermé », « OFF ».
    pub fn state_text(&self) -> &'static str {
        match (self.is_on_air(), self.is_on()) {
            (true, true) => "à l'antenne (ON, ouvert)",
            (false, true) => "ON, fermé",
            (true, false) => "ouvert, OFF",
            (false, false) => "OFF",
        }
    }

    /// Forme courte pour un statut (« à l'antenne », « ON, fermé », « OFF »).
    pub fn short_state_text(&self) -> &'static str {
        if self.is_on_air() && self.is_on() {
            "à l'antenne"
        } else {
            self.state_text()
        }
    }
}

/// Valeur d'un fader (type 0xC8), vue repetee ~25 fois par seconde pour le fader 2 (0x344, X = 0x12) : sens inconnu, informatif seulement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleFaderValue {
    pub fader: i32,
    pub value: u16,
    pub extra: u16,
}
