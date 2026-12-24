use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::audio_format::{AudioApi, AudioFormat, AudioOutputSettings};
use crate::backends::{AudioBackend, AudioOutput};
use crate::decoding::AudioDecoderFactory;
use crate::error::AudioError;
use crate::events::{AudioEvent, AudioEventKind, AudioEventReader, EventQueue};
use crate::mixing::MixBus;
use crate::monotonic_clock::stopwatch;
use crate::players::Player;
use crate::sync::{ThreadPriority, join_timeout, lock, spawn};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioEngineOptions {
    pub max_buffer_frames: usize,
    pub max_players_per_bus: usize,
    pub player_ring_seconds: usize,
    pub event_pump_interval_ms: u32,
    /// Simulation (tests, rejeu d'une heure) : pas de thread de pompe, l'appelant republie les evenements RT par
    /// [`AudioEngine::pump_events`] apres chaque bloc qu'il rend lui-meme. Jamais en production.
    pub manual_event_pump: bool,
}

impl Default for AudioEngineOptions {
    fn default() -> Self {
        AudioEngineOptions {
            max_buffer_frames: 8192,
            max_players_per_bus: 8,
            player_ring_seconds: 6,
            event_pump_interval_ms: 3,
            manual_event_pump: false,
        }
    }
}

/// Point d'entree du moteur : cree les bus, les players, ouvre les sorties et republie les evenements RT
/// vers des files lisibles par l'UI ou le serveur ([`AudioEventReader`]).
///
/// Toutes les methodes prennent `&self` : le moteur se partage en `Arc<AudioEngine>` entre l'automation, le cartwall et les ecoutes.
/// Il s'arrete au `drop`, ou avant par [`dispose`](Self::dispose).
pub struct AudioEngine {
    format: AudioFormat,
    backend: Arc<dyn AudioBackend>,
    decoders: Arc<dyn AudioDecoderFactory>,
    options: AudioEngineOptions,
    hub: Arc<EventHub>,
    events: AudioEventReader,
    players: Mutex<Players>,
    outputs: Mutex<Vec<Arc<dyn AudioOutput>>>,
    pump: Mutex<Option<JoinHandle<()>>>,
    next_player_id: AtomicI32,
}

#[derive(Default)]
struct Players {
    all: Vec<Arc<Player>>,
    /// Players rendus, par bus (adresse du bus, qui vit autant que le moteur).
    free: HashMap<usize, Vec<Arc<Player>>>,
}

/// Ce que la pompe partage avec le moteur : bus a vider, files a remplir.
struct EventHub {
    buses: Mutex<Vec<Arc<MixBus>>>,
    events: Arc<EventQueue>,
    subscribers: Mutex<Vec<Arc<EventQueue>>>,
    disposed: AtomicBool,
}

impl EventHub {
    fn publish(&self, event: AudioEvent) {
        self.events.push(event);
        for subscriber in lock(&self.subscribers).iter() {
            subscriber.push(event);
        }
    }

    fn publish_output(&self, kind: AudioEventKind, data: i64) {
        self.publish(AudioEvent::new(kind, -1, 0, stopwatch::timestamp(), data));
    }

    /// Republie les evenements RT des bus ; retourne le nombre republie.
    fn drain_buses(&self, buffer: &mut [AudioEvent]) -> usize {
        let buses = lock(&self.buses).clone();
        let mut total = 0;
        for bus in &buses {
            loop {
                let n = bus.drain(buffer);
                if n == 0 {
                    break;
                }
                total += n;
                for event in &buffer[..n] {
                    self.publish(*event);
                }
            }
        }
        total
    }

    fn pump_loop(&self, interval: Duration) {
        let mut buffer = [AudioEvent::default(); 256];
        while !self.disposed.load(Ordering::Acquire) {
            if self.drain_buses(&mut buffer) == 0 {
                std::thread::sleep(interval);
            }
        }
    }
}

fn bus_key(bus: &Arc<MixBus>) -> usize {
    Arc::as_ptr(bus).addr()
}

impl AudioEngine {
    pub fn new(
        format: AudioFormat,
        backend: Arc<dyn AudioBackend>,
        decoders: Arc<dyn AudioDecoderFactory>,
        options: AudioEngineOptions,
    ) -> Result<Self, AudioError> {
        if !format.is_valid() {
            return Err(AudioError::InvalidArgument(format!("Format du moteur invalide : {format}.")));
        }
        stopwatch::timestamp(); // pose l'origine de l'horloge hors du thread audio
        let queue = EventQueue::new();
        let hub = Arc::new(EventHub {
            buses: Mutex::default(),
            events: queue.clone(),
            subscribers: Mutex::default(),
            disposed: AtomicBool::new(false),
        });
        let pump = if options.manual_event_pump {
            None
        } else {
            let hub = hub.clone();
            let interval = Duration::from_millis(u64::from(options.event_pump_interval_ms));
            let thread = spawn("AudioEngine-EventPump", ThreadPriority::AboveNormal, move || {
                hub.pump_loop(interval)
            });
            Some(thread.map_err(|e| AudioError::io("Démarrage de la pompe d'événements impossible", e))?)
        };
        Ok(AudioEngine {
            format,
            backend,
            decoders,
            options,
            hub,
            events: AudioEventReader::new(queue),
            players: Mutex::default(),
            outputs: Mutex::default(),
            pump: Mutex::new(pump),
            next_player_id: AtomicI32::new(0),
        })
    }

    pub fn format(&self) -> AudioFormat {
        self.format
    }

    pub fn backend(&self) -> &Arc<dyn AudioBackend> {
        &self.backend
    }

    pub fn decoders(&self) -> &Arc<dyn AudioDecoderFactory> {
        &self.decoders
    }

    pub fn options(&self) -> AudioEngineOptions {
        self.options
    }

    pub fn buses(&self) -> Vec<Arc<MixBus>> {
        lock(&self.hub.buses).clone()
    }

    pub fn players(&self) -> Vec<Arc<Player>> {
        lock(&self.players).all.clone()
    }

    pub fn outputs(&self) -> Vec<Arc<dyn AudioOutput>> {
        lock(&self.outputs).clone()
    }

    /// Flux d'evenements moteur, hors thread audio. Jamais bloquant pour le RT. Un evenement lu ici n'est plus vu par un autre lecteur de ce
    /// flux : a garder a un lecteur unique et ponctuel. Un moteur qui tourne a cote d'un autre (automation, cartwall) prend
    /// [`subscribe_events`](Self::subscribe_events).
    pub fn events(&self) -> &AudioEventReader {
        &self.events
    }

    /// Une file a soi : chaque evenement publie a partir de maintenant y arrive, quoi que lisent les autres. Deux moteurs sur un meme flux se
    /// volent les evenements : la fin d'un titre lue par le cartwall n'arrive jamais a l'automation, et la ligne reste « a l'antenne » alors
    /// que le son est coupe.
    pub fn subscribe_events(&self) -> AudioEventSubscription {
        let queue = EventQueue::new();
        let mut subscribers = lock(&self.hub.subscribers);
        if self.hub.disposed.load(Ordering::Acquire) {
            queue.close();
        } else {
            subscribers.push(queue.clone());
        }
        AudioEventSubscription {
            hub: Arc::downgrade(&self.hub),
            reader: AudioEventReader::new(queue.clone()),
            queue,
        }
    }

    pub fn create_bus(&self, name: impl Into<String>) -> Result<Arc<MixBus>, AudioError> {
        let options = &self.options;
        let bus = MixBus::new(name.into(), self.format, options.max_players_per_bus, options.max_buffer_frames)?;
        let bus = Arc::new(bus);
        lock(&self.hub.buses).push(bus.clone());
        Ok(bus)
    }

    /// Player libre de ce bus s'il y en a un (voir [`release_player`](Self::release_player)), sinon un neuf : un bus n'a qu'un nombre borne de
    /// places.
    pub fn create_player(&self, bus: &Arc<MixBus>) -> Result<Arc<Player>, AudioError> {
        if let Some(player) = lock(&self.players).free.get_mut(&bus_key(bus)).and_then(Vec::pop) {
            return Ok(player);
        }
        let id = self.next_player_id.fetch_add(1, Ordering::Relaxed) + 1;
        let hub = Arc::downgrade(&self.hub); // lien faible : le moteur tient ses bus, qui tiennent leurs players
        let player = Arc::new(Player::new(
            id,
            self.format,
            self.decoders.clone(),
            self.options.max_buffer_frames,
            self.options.player_ring_seconds,
            Box::new(move |event| {
                if let Some(hub) = hub.upgrade() {
                    hub.publish(event);
                }
            }),
        )?);
        bus.attach(player.clone())?;
        lock(&self.players).all.push(player.clone());
        Ok(player)
    }

    /// Rend un player a son bus, arrete : il y reste attache (le fil audio lit la liste sans verrou) et resservira au prochain
    /// [`create_player`](Self::create_player). Sans cela, chaque antenne rouverte dans le meme processus prenait de nouvelles places sur le
    /// bus, jusqu'a « nombre maximal de players atteint ».
    pub fn release_player(&self, player: &Arc<Player>, bus: &Arc<MixBus>) -> Result<(), AudioError> {
        player.stop()?;
        player.arm_overlay(None);
        player.arm_duck(None);
        let mut players = lock(&self.players);
        let free = players.free.entry(bus_key(bus)).or_default();
        if !free.iter().any(|p| Arc::ptr_eq(p, player)) {
            free.push(player.clone());
        }
        Ok(())
    }

    /// Ouvre et demarre une sortie sur un bus. Si l'exclusif est refuse (peripherique occupe, format),
    /// repli en partage avec un evenement OutputFailed pour le journal.
    pub fn open_output(&self, bus: &Arc<MixBus>, settings: &AudioOutputSettings) -> Result<Arc<dyn AudioOutput>, AudioError> {
        if settings.format != self.format {
            return Err(AudioError::InvalidArgument(format!(
                "Le format de sortie ({}) doit etre celui du moteur ({}).",
                settings.format, self.format
            )));
        }
        let max_frames = self.options.max_buffer_frames;
        if settings.format.sample_rate as usize * settings.latency_ms as usize / 1000 > max_frames {
            return Err(AudioError::InvalidArgument(format!(
                "Latence {} ms > MaxBufferFrames ({max_frames}).",
                settings.latency_ms
            )));
        }

        let output = match self.backend.open_output(settings, bus.clone()) {
            Err(_) if settings.api == AudioApi::WasapiExclusive => {
                self.hub
                    .publish_output(AudioEventKind::OutputFailed, AudioApi::WasapiExclusive as i64);
                let shared = AudioOutputSettings {
                    api: AudioApi::WasapiShared,
                    ..settings.clone()
                };
                self.backend.open_output(&shared, bus.clone())?
            }
            result => result?,
        };
        bus.set_buffer_budget(output.buffer_frames());
        output.start()?;
        lock(&self.outputs).push(output.clone());
        self.hub
            .publish_output(AudioEventKind::OutputStarted, output.buffer_frames() as i64);
        Ok(output)
    }

    /// Ferme une sortie ouverte par [`open_output`](Self::open_output) (changement de peripherique a chaud). Le bus reste, ses players aussi :
    /// il ne rend simplement plus rien jusqu'a la prochaine ouverture. Jamais appele depuis le thread audio.
    pub fn close_output(&self, output: &Arc<dyn AudioOutput>) {
        {
            let mut outputs = lock(&self.outputs);
            let Some(index) = outputs.iter().position(|o| Arc::ptr_eq(o, output)) else {
                return;
            };
            outputs.remove(index);
        }
        output.stop();
        output.dispose();
        self.hub.publish_output(AudioEventKind::OutputStopped, 0);
    }

    /// Pompe manuelle ([`AudioEngineOptions::manual_event_pump`]) : republie tout de suite les evenements RT en attente, sur le
    /// thread appelant (celui qui rend les blocs). Sans l'option, le thread de pompe s'en charge et l'appel est refuse.
    pub fn pump_events(&self) -> Result<usize, AudioError> {
        if !self.options.manual_event_pump {
            return Err(AudioError::InvalidOperation(
                "PumpEvents demande ManualEventPump : le thread de pompe tourne deja.".to_owned(),
            ));
        }
        Ok(self.hub.drain_buses(&mut [AudioEvent::default(); 256]))
    }

    /// Ferme les sorties, arrete les players et termine les files d'evenements. Sans effet la seconde fois.
    pub fn dispose(&self) {
        if self.hub.disposed.swap(true, Ordering::AcqRel) {
            return;
        }
        for output in std::mem::take(&mut *lock(&self.outputs)) {
            output.dispose();
        }
        for player in self.players() {
            player.dispose();
        }
        if let Some(pump) = lock(&self.pump).take() {
            let _ = join_timeout(pump, Duration::from_secs(1));
        }
        self.hub.events.close();
        for subscriber in std::mem::take(&mut *lock(&self.hub.subscribers)) {
            subscriber.close();
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.dispose();
    }
}

/// Abonnement aux evenements du moteur audio ([`AudioEngine::subscribe_events`]) ; il se libere avec celui qui le lit.
pub struct AudioEventSubscription {
    hub: Weak<EventHub>,
    queue: Arc<EventQueue>,
    reader: AudioEventReader,
}

impl AudioEventSubscription {
    pub fn reader(&self) -> &AudioEventReader {
        &self.reader
    }

    /// Fin de l'abonnement : plus rien n'arrive, la file se termine une fois videe. Sans effet la seconde fois.
    pub fn dispose(&self) {
        if let Some(hub) = self.hub.upgrade() {
            lock(&hub.subscribers).retain(|q| !Arc::ptr_eq(q, &self.queue));
        }
        self.queue.close();
    }
}

impl Drop for AudioEventSubscription {
    fn drop(&mut self) {
        self.dispose();
    }
}
