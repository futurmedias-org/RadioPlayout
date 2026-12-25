//! Porte de `ConsoleLearning.cs`.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Mutex;

use radio_audio::TimeSpan;
use radio_contracts::{ArgumentError, DateTime};

use crate::clock::DateTimeSpans;
use crate::remote::console_framing::{ConsoleFrame, ConsoleFraming, console_hex};
use crate::remote::console_mapping::ConsoleTriggerKind;
use crate::remote::console_message::ConsoleMessage;
use crate::sync::lock;

/// Signature d'une trame de console : les octets attendus et un masque (0xFF = l'octet doit correspondre, 0x00 = indifferent). Apprise par l'exemple (ADR-0038) : le
/// protocole du RM2200D n'est pas public, on retient la trame vue pendant le geste.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ConsoleSignature {
    bytes: Vec<u8>,
    mask: Vec<u8>,
}

impl ConsoleSignature {
    /// Sans masque : tous les octets comptent.
    pub fn new(bytes: &[u8], mask: Option<&[u8]>) -> Result<Self, ArgumentError> {
        if bytes.is_empty() {
            return Err(ArgumentError("Une signature a au moins un octet".to_owned()));
        }
        if mask.is_some_and(|m| m.len() != bytes.len()) {
            return Err(ArgumentError("Le masque a la longueur de la signature".to_owned()));
        }
        Ok(ConsoleSignature {
            bytes: bytes.to_vec(),
            mask: mask.map_or_else(|| vec![0xFF; bytes.len()], <[u8]>::to_vec),
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn mask(&self) -> &[u8] {
        &self.mask
    }

    pub fn length(&self) -> usize {
        self.bytes.len()
    }

    pub fn hex(&self) -> String {
        console_hex::format(&self.bytes)
    }

    pub fn compact_hex(&self) -> String {
        console_hex::compact(&self.bytes)
    }

    pub fn mask_hex(&self) -> String {
        console_hex::compact(&self.mask)
    }

    pub fn is_exact(&self) -> bool {
        self.mask.iter().all(|m| *m == 0xFF)
    }

    /// Trame entiere identique sur les octets masques (blocs de 16).
    pub fn matches(&self, frame: &[u8]) -> bool {
        frame.len() == self.bytes.len() && frame.iter().zip(&self.bytes).zip(&self.mask).all(|((f, b), m)| (f ^ b) & m == 0)
    }

    /// Position de la signature dans un tampon (flux brut), a partir de `start`.
    pub fn index_in(&self, buffer: &[u8], start: usize) -> Option<usize> {
        let tail = buffer.get(start..)?;
        tail.windows(self.bytes.len()).position(|w| self.matches(w)).map(|at| start + at)
    }

    /// Copie avec un octet remplace (numerotation des faders).
    pub fn with_byte(&self, index: usize, value: u8) -> Self {
        let mut copy = self.clone();
        copy.bytes[index] = value;
        copy
    }

    /// Copie avec un octet rendu indifferent.
    pub fn ignoring(&self, index: usize) -> Self {
        let mut copy = self.clone();
        copy.mask[index] = 0;
        copy
    }

    pub fn parse(hex: &str, mask_hex: Option<&str>) -> Result<Self, ArgumentError> {
        Self::try_parse(Some(hex), mask_hex).ok_or_else(|| ArgumentError(format!("Signature illisible : « {hex} »")))
    }

    pub fn try_parse(hex: Option<&str>, mask_hex: Option<&str>) -> Option<Self> {
        let bytes = console_hex::try_parse(hex)?;
        let mask = match mask_hex.filter(|m| !m.trim().is_empty()) {
            Some(mask) => Some(console_hex::try_parse(Some(mask))?),
            None => None,
        };
        Self::new(&bytes, mask.as_deref()).ok()
    }
}

impl fmt::Display for ConsoleSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex())?;
        if self.is_exact() {
            Ok(())
        } else {
            write!(f, " / {}", self.mask_hex())
        }
    }
}

/// Declencheur nomme. Appris (Learned) : signature de l'etat actif (« fader ouvert », « touche enfoncee ») et, pour une bascule, celle de l'etat relache. Type (protocole
/// decode) : le fader suivi (bit a l'antenne ou bit ON de son etat) ou l'identifiant de touche ; le front relache n'est signale que si `with_release` (regle suivie).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleTrigger {
    pub key: String,
    pub on: Option<ConsoleSignature>,
    pub off: Option<ConsoleSignature>,
    pub kind: ConsoleTriggerKind,
    pub fader: Option<i32>,
    pub key_id: Option<i32>,
    pub with_release: bool,
}

impl ConsoleTrigger {
    fn typed(key: &str, kind: ConsoleTriggerKind, with_release: bool) -> Self {
        ConsoleTrigger {
            key: key.to_owned(),
            on: None,
            off: None,
            kind,
            fader: None,
            key_id: None,
            with_release,
        }
    }

    /// Trame apprise, avec celle du relachement pour une bascule.
    pub fn learned(key: &str, on: ConsoleSignature, off: Option<ConsoleSignature>) -> Self {
        ConsoleTrigger {
            on: Some(on),
            off,
            ..Self::typed(key, ConsoleTriggerKind::Learned, true)
        }
    }

    /// Fader a l'antenne (bit 0x4000) ou voie ON (bit 0x2000) du fader `fader`.
    pub fn for_fader(key: &str, fader: i32, on_air: bool, with_release: bool) -> Self {
        let kind = if on_air {
            ConsoleTriggerKind::FaderOnAir
        } else {
            ConsoleTriggerKind::FaderOn
        };
        ConsoleTrigger {
            fader: Some(fader),
            ..Self::typed(key, kind, with_release)
        }
    }

    /// Touche par identifiant (appui = actif, relachement = relache).
    pub fn for_key(key: &str, key_id: i32, with_release: bool) -> Self {
        ConsoleTrigger {
            key_id: Some(key_id),
            ..Self::typed(key, ConsoleTriggerKind::Key, with_release)
        }
    }

    pub fn is_typed(&self) -> bool {
        self.kind != ConsoleTriggerKind::Learned
    }

    /// Le declencheur signale aussi le front relache (bascule) : signature de repos apprise, ou declencheur type d'une regle suivie.
    pub fn has_release(&self) -> bool {
        if self.is_typed() { self.with_release } else { self.off.is_some() }
    }

    /// Etat actif / relache porte par un message decode pour ce declencheur ; `None` si le message ne le concerne pas.
    pub fn evaluate(&self, message: &ConsoleMessage) -> Option<bool> {
        match (self.kind, message) {
            (ConsoleTriggerKind::FaderOnAir, ConsoleMessage::FaderState(s)) if self.fader == Some(s.fader) => Some(s.is_on_air()),
            (ConsoleTriggerKind::FaderOn, ConsoleMessage::FaderState(s)) if self.fader == Some(s.fader) => Some(s.is_on()),
            (ConsoleTriggerKind::Key, ConsoleMessage::Key(k)) if self.key_id == Some(k.id.into()) => Some(k.pressed),
            _ => None,
        }
    }
}

/// Front detecte : la cle du declencheur, actif (up) ou relache (down), et l'heure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleEdge {
    pub key: String,
    pub is_on: bool,
    pub utc: DateTime,
}

impl ConsoleEdge {
    pub fn edge(&self) -> &'static str {
        if self.is_on { "up" } else { "down" }
    }
}

/// Reconnaissance des declencheurs a l'antenne. Declencheurs types : chaque trame est decodee ([`ConsoleMessage::parse`]) et l'etat du fader (a l'antenne, ON) ou de la
/// touche est suivi par declencheur : etat inconnu → un message « a l'antenne » declenche l'activation, un message « ferme » declenche le relachement (un STOP
/// inoffensif) ; ensuite seuls les changements comptent, le meme message ne declenche jamais deux fois. Declencheurs appris : correspondance exacte sur les octets
/// masques (trames) ou recherche de motif dans une fenetre glissante (flux brut). Dans les deux cas : fronts (une transition signalee une fois) et anti-rebond (aucune
/// transition d'une meme cle a moins de 50 ms de la precedente).
#[derive(Debug)]
pub struct ConsoleMatcher {
    debounce: TimeSpan,
    framing: ConsoleFraming,
    inner: Mutex<Matcher>,
}

#[derive(Debug, Default)]
struct Matcher {
    triggers: Vec<ConsoleTrigger>,
    states: HashMap<String, State>,
    window: Vec<u8>,
}

#[derive(Debug, Default)]
struct State {
    is_on: Option<bool>,
    last_transition_utc: Option<DateTime>,
}

struct Hit {
    position: usize,
    /// Rang du declencheur.
    trigger: usize,
    is_on: bool,
}

const RAW_WINDOW: usize = 1024;

impl ConsoleMatcher {
    pub const DEFAULT_DEBOUNCE: TimeSpan = TimeSpan::from_millis(50);

    pub fn new(triggers: impl IntoIterator<Item = ConsoleTrigger>, framing: ConsoleFraming) -> Self {
        Self::with_debounce(triggers, framing, Self::DEFAULT_DEBOUNCE)
    }

    pub fn with_debounce(triggers: impl IntoIterator<Item = ConsoleTrigger>, framing: ConsoleFraming, debounce: TimeSpan) -> Self {
        ConsoleMatcher {
            debounce,
            framing,
            inner: Mutex::new(Matcher {
                triggers: triggers.into_iter().collect(),
                ..Matcher::default()
            }),
        }
    }

    pub fn triggers(&self) -> Vec<ConsoleTrigger> {
        lock(&self.inner).triggers.clone()
    }

    /// Les cles gardees gardent leur etat.
    pub fn set_triggers(&self, triggers: impl IntoIterator<Item = ConsoleTrigger>) {
        let triggers: Vec<ConsoleTrigger> = triggers.into_iter().collect();
        let mut inner = lock(&self.inner);
        inner.states.retain(|key, _| triggers.iter().any(|t| t.key == *key));
        inner.triggers = triggers;
    }

    pub fn reset(&self) {
        let mut inner = lock(&self.inner);
        inner.states.clear();
        inner.window.clear();
    }

    pub fn feed_frame(&self, frame: &ConsoleFrame) -> Vec<ConsoleEdge> {
        self.feed(&frame.bytes, frame.utc)
    }

    pub fn feed(&self, bytes: &[u8], utc: DateTime) -> Vec<ConsoleEdge> {
        let mut inner = lock(&self.inner);
        if inner.triggers.is_empty() || bytes.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        if inner.triggers.iter().any(|t| !t.is_typed() && t.on.is_some()) {
            if self.framing == ConsoleFraming::Raw {
                inner.collect_raw(bytes, &mut hits);
            } else {
                inner.collect_block(bytes, &mut hits);
            }
        }
        inner.collect_typed(bytes, &mut hits);
        hits.sort_by_key(|h| h.position);

        let Matcher { triggers, states, .. } = &mut *inner;
        let mut edges = Vec::new();
        for hit in hits {
            let trigger = &triggers[hit.trigger];
            let state = states.entry(trigger.key.clone()).or_default();
            let is_toggle = trigger.has_release();
            if is_toggle && state.is_on == Some(hit.is_on) {
                continue; // etat deja connu : pas un front
            }
            if !is_toggle && !hit.is_on {
                continue; // pas de relachement pour une impulsion
            }
            if state
                .last_transition_utc
                .is_some_and(|last| utc >= last && utc.since(last) < self.debounce)
            {
                continue; // rebond
            }
            state.is_on = is_toggle.then_some(hit.is_on);
            state.last_transition_utc = Some(utc);
            edges.push(ConsoleEdge {
                key: trigger.key.clone(),
                is_on: hit.is_on,
                utc,
            });
        }
        edges
    }
}

impl Matcher {
    /// Declencheurs types : la trame decodee donne, pour chaque declencheur concerne, l'etat actif ou relache qu'elle porte.
    fn collect_typed(&self, bytes: &[u8], hits: &mut Vec<Hit>) {
        if !self.triggers.iter().any(ConsoleTrigger::is_typed) {
            return;
        }
        let Some(message) = ConsoleMessage::parse(bytes) else {
            return;
        };
        for (trigger, t) in self.triggers.iter().enumerate() {
            if let Some(is_on) = t.evaluate(&message) {
                hits.push(Hit {
                    position: 0,
                    trigger,
                    is_on,
                });
            }
        }
    }

    fn learned(&self) -> impl Iterator<Item = (usize, &ConsoleSignature, Option<&ConsoleSignature>)> {
        self.triggers
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.is_typed())
            .filter_map(|(i, t)| Some((i, t.on.as_ref()?, t.off.as_ref())))
    }

    fn collect_block(&self, frame: &[u8], hits: &mut Vec<Hit>) {
        for (trigger, on, off) in self.learned() {
            let is_on = if in_block(on, frame) {
                true
            } else if off.is_some_and(|off| in_block(off, frame)) {
                false
            } else {
                continue;
            };
            hits.push(Hit {
                position: 0,
                trigger,
                is_on,
            });
        }
    }

    fn collect_raw(&mut self, bytes: &[u8], hits: &mut Vec<Hit>) {
        self.window.extend_from_slice(bytes);
        let excess = self.window.len().saturating_sub(RAW_WINDOW);
        self.window.drain(..excess);
        let new_start = self.window.len().saturating_sub(bytes.len()); // premier octet neuf dans la fenetre
        for (trigger, on, off) in self.learned() {
            self.search(trigger, on, true, new_start, hits);
            if let Some(off) = off {
                self.search(trigger, off, false, new_start, hits);
            }
        }
    }

    /// Toutes les occurrences qui se terminent dans les octets neufs (une occurrence chevauchant l'ancien et le neuf compte une fois).
    fn search(&self, trigger: usize, s: &ConsoleSignature, is_on: bool, new_start: usize, hits: &mut Vec<Hit>) {
        let mut from = (new_start + 1).saturating_sub(s.length());
        while let Some(position) = s.index_in(&self.window, from) {
            hits.push(Hit { position, trigger, is_on });
            from = position + 1;
        }
    }
}

/// Signature de meme longueur : trame entiere ; plus courte (importee d'un flux brut) : cherchee dans la trame.
fn in_block(s: &ConsoleSignature, frame: &[u8]) -> bool {
    s.index_in(frame, 0).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LearnPhase {
    Idle,
    Baseline,
    Gesture,
    Finished,
}

/// Apprentissage par l'exemple : une periode d'inactivite donne le bruit de fond (trames identiques et familles de trames dont seule la charge varie : mesureurs,
/// battements), puis les trames nouvelles vues pendant le geste sont les candidates. Une bascule s'apprend en deux etapes (ouverture puis fermeture) : les candidates de
/// l'etape precedente deviennent du bruit pour la suivante.
#[derive(Debug)]
pub struct LearnSession {
    framing: ConsoleFraming,
    baseline_duration: TimeSpan,
    phase: LearnPhase,
    baseline_ends_utc: DateTime,
    baseline_frames: usize,
    gesture_frames: usize,
    step: i32,
    last_step_frames: usize,
    first_candidate_utc: Option<DateTime>,
    noise: HashSet<Vec<u8>>,
    families: HashMap<Vec<u8>, HashSet<Vec<u8>>>,
    variable_families: HashSet<Vec<u8>>,
    candidates: Vec<ConsoleSignature>,
}

impl LearnSession {
    pub const DEFAULT_BASELINE_DURATION: TimeSpan = TimeSpan::from_secs(2);
    /// Octets d'en-tete qui identifient une famille de trames (identifiant de commande dans un bloc CAN : longueur, 0, id x 4).
    pub const FAMILY_PREFIX_LENGTH: usize = 6;
    /// Repetitions a partir desquelles une trame recente est un battement ([`seed_baseline`](Self::seed_baseline)).
    pub const MIN_REPEATS: usize = 3;

    pub fn new(framing: ConsoleFraming, baseline_duration: TimeSpan) -> Self {
        LearnSession {
            framing,
            baseline_duration,
            phase: LearnPhase::Idle,
            baseline_ends_utc: DateTime::MIN,
            baseline_frames: 0,
            gesture_frames: 0,
            step: 0,
            last_step_frames: 0,
            first_candidate_utc: None,
            noise: HashSet::new(),
            families: HashMap::new(),
            variable_families: HashSet::new(),
            candidates: Vec::new(),
        }
    }

    pub fn framing(&self) -> ConsoleFraming {
        self.framing
    }

    pub fn baseline_duration(&self) -> TimeSpan {
        self.baseline_duration
    }

    pub fn phase(&self) -> LearnPhase {
        self.phase
    }

    pub fn baseline_ends_utc(&self) -> DateTime {
        self.baseline_ends_utc
    }

    pub fn baseline_frames(&self) -> usize {
        self.baseline_frames
    }

    pub fn gesture_frames(&self) -> usize {
        self.gesture_frames
    }

    /// Trames distinctes retenues comme bruit (exactes) et familles a charge variable.
    pub fn noise_count(&self) -> usize {
        self.noise.len() + self.variable_families.len()
    }

    pub fn step(&self) -> i32 {
        self.step
    }

    /// Trames recues pendant l'etape qui vient d'etre close (message d'echec : « n trames recues, toutes deja connues »).
    pub fn last_step_frames(&self) -> usize {
        self.last_step_frames
    }

    pub fn first_candidate_utc(&self) -> Option<DateTime> {
        self.first_candidate_utc
    }

    pub fn candidates(&self) -> &[ConsoleSignature] {
        &self.candidates
    }

    /// Bruit connu avant meme la periode d'ecoute : les trames de la derniere minute qui se sont repetees au moins `min_repeats` fois (battements) et les familles a charge
    /// variable nourries en continu (mesureurs : au moins trois charges distinctes et dix trames). Un geste isole fait juste avant, ou quelques touches de la meme
    /// famille, ne passent pas pour du bruit.
    pub fn seed_baseline<'a>(&mut self, recent: impl IntoIterator<Item = &'a ConsoleFrame>, min_repeats: usize) {
        let mut counts: HashMap<&[u8], usize> = HashMap::new();
        for f in recent {
            *counts.entry(&f.bytes).or_default() += 1;
        }
        let mut families: HashMap<&[u8], (usize, usize)> = HashMap::new();
        for (bytes, n) in &counts {
            let (payloads, total) = families.entry(family(bytes)).or_default();
            *payloads += 1;
            *total += n;
        }
        let repeated = counts.iter().filter(|(_, n)| **n >= min_repeats.max(1));
        self.noise.extend(repeated.map(|(bytes, _)| bytes.to_vec()));
        let variable = families.iter().filter(|(_, (payloads, total))| *payloads >= 3 && *total >= 10);
        self.variable_families.extend(variable.map(|(f, _)| f.to_vec()));
    }

    pub fn start(&mut self, utc: DateTime) {
        self.phase = LearnPhase::Baseline;
        self.baseline_ends_utc = utc.plus(self.baseline_duration);
        self.step = 1;
    }

    /// Fin de la periode d'ecoute : les trames suivantes sont celles du geste.
    pub fn begin_gesture(&mut self) {
        self.phase = LearnPhase::Gesture;
        self.first_candidate_utc = None;
    }

    /// Une trame recue ; vrai si elle est retenue comme candidate (phase du geste, trame nouvelle).
    pub fn feed(&mut self, frame: &ConsoleFrame) -> bool {
        match self.phase {
            LearnPhase::Baseline => {
                self.baseline_frames += 1;
                self.noise.insert(frame.bytes.clone());
                let fam = family(&frame.bytes);
                let seen = self.families.entry(fam.to_vec()).or_default();
                seen.insert(frame.bytes.clone());
                if seen.len() >= 2 {
                    self.variable_families.insert(fam.to_vec());
                }
                false
            }
            LearnPhase::Gesture => {
                self.gesture_frames += 1;
                if self.is_noise(&frame.bytes) || self.candidates.iter().any(|c| c.bytes == frame.bytes) {
                    return false;
                }
                let Ok(signature) = ConsoleSignature::new(&frame.bytes, None) else {
                    return false; // trame vide : aucun lecteur n'en livre
                };
                self.candidates.push(signature);
                self.first_candidate_utc.get_or_insert(frame.utc);
                true
            }
            LearnPhase::Idle | LearnPhase::Finished => false,
        }
    }

    /// Trame connue, famille a charge variable, ou — protocole decode — mesureurs et valeurs de fader, qui ne sont jamais un geste.
    pub fn is_noise(&self, bytes: &[u8]) -> bool {
        self.noise.contains(bytes)
            || self.variable_families.contains(family(bytes))
            || self.framing == ConsoleFraming::Dhd
                && matches!(
                    ConsoleMessage::parse(bytes),
                    Some(ConsoleMessage::Meters(_) | ConsoleMessage::FaderValue(_))
                )
    }

    /// Clot l'etape : retourne les candidates (ordre d'apparition) et les range dans le bruit pour l'etape suivante (l'etat « ouvert » repete par la console ne doit pas
    /// passer pour la fermeture).
    pub fn next_step(&mut self) -> Vec<ConsoleSignature> {
        let result = std::mem::take(&mut self.candidates);
        self.noise.extend(result.iter().map(|c| c.bytes.clone()));
        self.first_candidate_utc = None;
        self.last_step_frames = std::mem::take(&mut self.gesture_frames);
        self.step += 1;
        result
    }

    pub fn finish(&mut self) {
        self.phase = LearnPhase::Finished;
    }
}

impl Default for LearnSession {
    fn default() -> Self {
        Self::new(ConsoleFraming::Dhd, Self::DEFAULT_BASELINE_DURATION)
    }
}

fn family(bytes: &[u8]) -> &[u8] {
    &bytes[..bytes.len().min(LearnSession::FAMILY_PREFIX_LENGTH)]
}

/// Octet qui porte le numero de voie, deduit de deux faders consecutifs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelField {
    pub byte_index: usize,
    pub step: i32,
    pub base_value: i32,
}

impl ChannelField {
    /// Valeur de l'octet pour la voie `channel` (1 = la premiere apprise) ; `None` hors de 0..255.
    pub fn value_for(&self, channel: i32) -> Option<u8> {
        u8::try_from(self.base_value + (channel - 1) * self.step).ok()
    }
}

/// Numerotation des faders : les trames des faders 1 et 2 ne doivent differer que par un octet ; l'ecart est le pas.
pub mod channel_inference {
    use super::{ChannelField, ConsoleSignature};

    pub fn detect(first: &ConsoleSignature, second: &ConsoleSignature) -> Option<ChannelField> {
        if first.length() != second.length() {
            return None;
        }
        let mut different = (0..first.length()).filter(|i| {
            let i = *i;
            first.mask()[i] != 0 && second.mask()[i] != 0 && first.bytes()[i] != second.bytes()[i]
        });
        let byte_index = different.next()?;
        if different.next().is_some() {
            return None; // deux octets differents : rien de sur
        }
        let base_value = i32::from(first.bytes()[byte_index]);
        Some(ChannelField {
            byte_index,
            step: i32::from(second.bytes()[byte_index]) - base_value,
            base_value,
        })
    }

    /// Signature proposee pour une voie ; `None` si l'octet sortirait de 0..255.
    pub fn propose(first: &ConsoleSignature, field: &ChannelField, channel: i32) -> Option<ConsoleSignature> {
        field.value_for(channel).map(|v| first.with_byte(field.byte_index, v))
    }

    /// Voies proposees a la suite des deux apprises, d'habitude de 3 a 16 ; s'arrete a la premiere impossible.
    pub fn propose_all(
        first: &ConsoleSignature,
        field: &ChannelField,
        channels: impl IntoIterator<Item = i32>,
    ) -> Vec<(i32, ConsoleSignature)> {
        channels
            .into_iter()
            .map_while(|c| propose(first, field, c).map(|s| (c, s)))
            .collect()
    }
}
