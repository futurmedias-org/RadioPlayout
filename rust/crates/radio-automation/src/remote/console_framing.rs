//! Porte de `ConsoleFraming.cs`.

use radio_contracts::{DateTime, wire_enum};

wire_enum! {
    /// Decoupage du flux TCP d'une console de studio en trames (ADR-0038).
    pub enum ConsoleFraming {
        /// Blocs fixes de 16 octets, comme le tunnel CAN des consoles DHD ([longueur 0..8][0][identifiant x 4][donnees x 8][0][0]) : un bloc est « plausible » quand
        /// l'octet 1 et les octets 14-15 sont nuls ; le lecteur se recale d'un octet a la fois quand le flux n'est plus aligne. Premiere hypothese (fausse) du
        /// RM2200D, conservee pour les anciens fichiers.
        Blocks16 = 0,
        /// Aucun decoupage : chaque lecture TCP est une trame ; les signatures se cherchent comme des motifs dans une fenetre glissante.
        Raw = 1,
        /// Protocole reel du RM2200D (capture du 2026-09-24) : chaque message = FD (debut) + LEN (longueur de la charge utile apres desechappement) + LEN octets ; un
        /// octet de charge utile 0xF8..0xFF est transmis « F8 n » (n = son quartet bas) ; FD n'apparait jamais dans une charge utile, tout FD est un debut de
        /// message. La trame livree = FD LEN charge-utile-desechappee. Choix par defaut.
        Dhd = 2,
    }
}

/// Une trame recue de la console : horodatage UTC, octets, mode de decoupage qui l'a produite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleFrame {
    pub utc: DateTime,
    pub bytes: Vec<u8>,
    pub framing: ConsoleFraming,
}

impl ConsoleFrame {
    /// « 0A 00 11 0E … » (lisible a l'ecran).
    pub fn hex(&self) -> String {
        console_hex::format(&self.bytes)
    }

    /// « 0A00110E… » (cles, fichiers, comparaisons).
    pub fn compact_hex(&self) -> String {
        console_hex::compact(&self.bytes)
    }
}

/// Octets en hexadecimal et retour ; tolerant aux espaces, tirets et deux-points a la lecture.
pub mod console_hex {
    use std::fmt::Write;

    use radio_contracts::ArgumentError;

    pub fn format(bytes: &[u8]) -> String {
        join(bytes, " ")
    }

    pub fn compact(bytes: &[u8]) -> String {
        join(bytes, "")
    }

    fn join(bytes: &[u8], separator: &str) -> String {
        let mut text = String::with_capacity(bytes.len() * 3);
        for (i, b) in bytes.iter().enumerate() {
            if i > 0 {
                text.push_str(separator);
            }
            write!(text, "{b:02X}").expect("ecrire dans une chaine n'echoue pas");
        }
        text
    }

    pub fn try_parse(text: Option<&str>) -> Option<Vec<u8>> {
        let digits: Vec<u8> = text?
            .chars()
            .filter(|c| !(c.is_whitespace() || matches!(c, '-' | ':' | ',')))
            .map(|c| c.to_digit(16).map(|d| d as u8))
            .collect::<Option<_>>()?;
        if digits.is_empty() || digits.len() % 2 != 0 {
            return None;
        }
        Some(digits.chunks(2).map(|d| d[0] << 4 | d[1]).collect())
    }

    pub fn parse(text: &str) -> Result<Vec<u8>, ArgumentError> {
        try_parse(Some(text)).ok_or_else(|| ArgumentError(format!("Hexadécimal illisible : « {text} »")))
    }
}

/// Assemble les octets recus en trames selon le mode choisi. Sans etat partage : une instance par connexion.
///
/// DHD : automate debut (FD) → longueur → charge utile avec desechappement, un echappement en attente survivant entre deux [`push`](Self::push) ; les octets avant un FD
/// sont jetes (un recalage par trou), une longueur nulle ou superieure a [`DHD_MAX_LENGTH`](Self::DHD_MAX_LENGTH) est du bruit, un message coupe par un nouveau FD est
/// abandonne. Jamais de message partiel : [`drain`](Self::drain) ne livre rien, [`flush`](Self::flush) jette.
///
/// Blocs de 16 : un bloc plausible en tete est livre tout de suite ; une tete non plausible declenche une recherche de recalage (un decalage de 1 a 15 octets suivi de
/// deux blocs plausibles) ; faute de recalage et avec assez de donnees, le bloc est livre tel quel (tous les blocs n'ont pas forcement les marqueurs).
/// [`drain`](Self::drain) livre ce qui attend apres un silence du flux.
#[derive(Debug)]
pub struct ConsoleFrameReader {
    framing: ConsoleFraming,
    /// Blocs de 16 : octets en attente.
    buffer: Vec<u8>,
    dhd: Dhd,
    resyncs: i64,
    discarded_bytes: i64,
}

/// Automate DHD.
#[derive(Debug)]
enum Dhd {
    WaitStart,
    WaitLength,
    Payload {
        length: usize,
        payload: Vec<u8>,
        escape_pending: bool,
        /// Octets du message en cours tels que lus sur le fil (FD, LEN, charge utile echappee) : jetes si le message n'aboutit pas.
        wire: usize,
    },
}

impl Dhd {
    fn wire(&self) -> usize {
        match self {
            Dhd::WaitStart => 0,
            Dhd::WaitLength => 1,
            Dhd::Payload { wire, .. } => *wire,
        }
    }
}

impl ConsoleFrameReader {
    pub const BLOCK_SIZE: usize = 16;
    /// Octet de debut de message du RM2200D.
    pub const DHD_START: u8 = 0xFD;
    /// Octet d'echappement : « F8 n » transporte 0xF0 | n (les valeurs 0xF8..0xFF de la charge utile).
    pub const DHD_ESCAPE: u8 = 0xF8;
    /// Longueur de charge utile au-dela de laquelle un en-tete est tenu pour du bruit (le plus long message vu fait 14 octets).
    pub const DHD_MAX_LENGTH: usize = 64;
    /// Octets necessaires pour juger qu'un flux non plausible en tete n'a simplement pas de marqueurs (trois blocs).
    const DECISION_BYTES: usize = Self::BLOCK_SIZE * 3;

    pub fn new(framing: ConsoleFraming) -> Self {
        ConsoleFrameReader {
            framing,
            buffer: Vec::new(),
            dhd: Dhd::WaitStart,
            resyncs: 0,
            discarded_bytes: 0,
        }
    }

    pub fn framing(&self) -> ConsoleFraming {
        self.framing
    }

    /// Nombre de recalages effectues (trous d'octets jetes pour retrouver un debut de message ou l'alignement).
    pub fn resyncs(&self) -> i64 {
        self.resyncs
    }

    pub fn discarded_bytes(&self) -> i64 {
        self.discarded_bytes
    }

    /// Octets en attente : d'un bloc complet ou d'une decision (blocs de 16), du reste du message en cours (DHD).
    pub fn buffered(&self) -> usize {
        if self.framing == ConsoleFraming::Dhd {
            self.dhd.wire()
        } else {
            self.buffer.len()
        }
    }

    /// [len 0..8][0][id x4][data x8][0][0] : octet 1 et octets 14-15 nuls, longueur de donnees au plus 8.
    pub fn is_plausible_block(block: &[u8]) -> bool {
        block.len() == Self::BLOCK_SIZE && block[1] == 0 && block[14] == 0 && block[15] == 0 && block[0] <= 8
    }

    /// Ajoute des octets recus et retourne les trames completes (aucune, une ou plusieurs).
    pub fn push(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        if data.is_empty() {
            return Vec::new();
        }
        match self.framing {
            ConsoleFraming::Raw => vec![data.to_vec()],
            ConsoleFraming::Dhd => self.push_dhd(data),
            _ => {
                self.buffer.extend_from_slice(data);
                self.extract(false)
            }
        }
    }

    /// Apres un silence du flux : livre les blocs complets en attente meme sans marqueurs (un evenement isole ne doit pas attendre le suivant). Rien en DHD ni en
    /// brut.
    pub fn drain(&mut self) -> Vec<Vec<u8>> {
        if self.framing == ConsoleFraming::Blocks16 {
            self.extract(true)
        } else {
            Vec::new()
        }
    }

    /// Fin de connexion : les blocs complets sont livres, le reste (bloc partiel, message DHD inacheve) est jete.
    pub fn flush(&mut self) -> Vec<Vec<u8>> {
        let frames = self.drain();
        self.discarded_bytes += self.buffered() as i64;
        self.reset();
        frames
    }

    pub fn reset(&mut self) {
        self.buffer.clear();
        self.dhd = Dhd::WaitStart;
    }

    // ------------------------------------------------------------------ DHD : FD LEN charge utile echappee

    fn push_dhd(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        let mut hole = 0; // octets jetes d'affilee (un seul recalage par trou)
        for &b in data {
            if b == Self::DHD_START {
                // Tout FD est un debut : un message en cours qui n'a pas abouti est abandonne (ses octets sont jetes).
                hole += self.dhd.wire();
                self.dhd = Dhd::WaitLength;
                continue;
            }
            match &mut self.dhd {
                Dhd::WaitStart => hole += 1,
                Dhd::WaitLength if b == 0 || usize::from(b) > Self::DHD_MAX_LENGTH => {
                    // en-tete aberrant : du bruit, on cherche le FD suivant
                    hole += 2;
                    self.dhd = Dhd::WaitStart;
                }
                Dhd::WaitLength => {
                    let length = usize::from(b);
                    self.dhd = Dhd::Payload {
                        length,
                        payload: Vec::with_capacity(length),
                        escape_pending: false,
                        wire: 2,
                    };
                }
                Dhd::Payload {
                    length,
                    payload,
                    escape_pending,
                    wire,
                } => {
                    *wire += 1;
                    if *escape_pending {
                        payload.push(0xF0 | (b & 0x0F));
                        *escape_pending = false;
                    } else if b == Self::DHD_ESCAPE {
                        *escape_pending = true;
                        continue;
                    } else {
                        payload.push(b);
                    }
                    if payload.len() == *length {
                        let mut frame = vec![Self::DHD_START, *length as u8];
                        frame.append(payload);
                        frames.push(frame);
                        self.dhd = Dhd::WaitStart;
                        self.close_hole(&mut hole);
                    }
                }
            }
        }
        self.close_hole(&mut hole);
        frames
    }

    fn close_hole(&mut self, hole: &mut usize) {
        if *hole > 0 {
            self.discarded_bytes += *hole as i64;
            self.resyncs += 1;
            *hole = 0;
        }
    }

    // ------------------------------------------------------------------ Blocs de 16

    fn extract(&mut self, force: bool) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        while self.buffer.len() >= Self::BLOCK_SIZE {
            if !Self::is_plausible_block(&self.buffer[..Self::BLOCK_SIZE]) {
                if let Some(offset) = self.find_resync_offset() {
                    self.buffer.drain(..offset);
                    self.resyncs += 1;
                    self.discarded_bytes += offset as i64;
                    continue;
                }
                // Pas de recalage possible : soit il manque des octets pour juger, soit le flux n'a pas de marqueurs (on livre tel quel).
                if self.buffer.len() < Self::DECISION_BYTES && !force {
                    break;
                }
            }
            frames.push(self.buffer.drain(..Self::BLOCK_SIZE).collect());
        }
        frames
    }

    /// Plus petit decalage 1..15 suivi de deux blocs plausibles consecutifs ; `None` si aucun (ou pas assez d'octets pour le voir).
    fn find_resync_offset(&self) -> Option<usize> {
        (1..Self::BLOCK_SIZE).find(|o| {
            self.buffer
                .get(*o..*o + 2 * Self::BLOCK_SIZE)
                .is_some_and(|two| two.chunks(Self::BLOCK_SIZE).all(Self::is_plausible_block))
        })
    }
}
