use std::sync::{Arc, Mutex};

use radio_contracts::{DateTime, EncoderProfileDto, EncoderStatusDto, ItemKind, NowPlayingDto};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tracing::Instrument;

use crate::now_playing::{NowPlayingExporter, NowPlayingOptions, now_playing_formatter};
use crate::pcm_source::PcmSource;
use crate::stream_encoder::{StreamEncoder, StreamEncoderOptions};
use crate::support::{Event, io_message, lock};

/// Source d'un encodeur, fournie a son demarrage (prise du routeur : traite ou brut selon le profil, ADR-0041) ; elle est abandonnee, donc
/// liberee, a l'arret de son encodeur.
pub type SourceFactory = Arc<dyn Fn(&EncoderProfileDto) -> Arc<dyn PcmSource> + Send + Sync>;

/// Les encodeurs d'une station : demarres / arretes / redemarres selon les profils actifs, titre en cours propage aux flux (selon le mode de
/// chaque profil) et a l'export now-playing. Sans dependance au moteur d'automation : l'hote appelle [`set_now_playing`](Self::set_now_playing)
/// au depart de chaque element.
///
/// A creer dans un runtime tokio a plusieurs fils ; un appel a [`apply`](Self::apply) a la fois.
pub struct EncoderManager {
    station_id: i32,
    station_code: String,
    ffmpeg: String,
    sources: SourceFactory,
    encoder_options: StreamEncoderOptions,
    runtime: Handle,
    encoders: Mutex<Slots>,
    now_playing: Mutex<NowPlaying>,
    status_changed: Arc<Event<EncoderStatusDto>>,
    incident: Arc<Event<str>>,
}

struct Entry {
    profile: EncoderProfileDto,
    encoder: Arc<StreamEncoder>,
}

/// Encodeurs par profil, dans l'ordre d'un `Dictionary` de .NET (celui de la liste des statuts) : une place liberee est reprise par le prochain
/// ajout, un profil modifie garde donc la sienne.
#[derive(Default)]
struct Slots {
    entries: Vec<Option<Entry>>,
    free: Vec<usize>,
}

impl Slots {
    fn iter(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().flatten()
    }

    fn insert(&mut self, entry: Entry) {
        match self.free.pop() {
            Some(slot) => self.entries[slot] = Some(entry),
            None => self.entries.push(Some(entry)),
        }
    }

    /// Retire et rend les encodeurs dont le profil n'est plus dans `wanted`, a l'identique.
    fn take_unwanted(&mut self, wanted: &[EncoderProfileDto]) -> Vec<Entry> {
        let mut removed = Vec::new();
        for (slot, entry) in self.entries.iter_mut().enumerate() {
            if let Some(entry) = entry.take_if(|e| !wanted.contains(&e.profile)) {
                self.free.push(slot);
                removed.push(entry);
            }
        }
        removed
    }
}

struct NowPlaying {
    options: NowPlayingOptions,
    exporter: NowPlayingExporter,
    display: Option<String>,
    current: Option<NowPlayingDto>,
}

impl EncoderManager {
    /// `now_playing` : `None` = reglages par defaut, avec le code de la station pour titre par defaut.
    pub fn new(
        station_id: i32,
        station_code: &str,
        ffmpeg_path: &str,
        sources: SourceFactory,
        now_playing: Option<NowPlayingOptions>,
        encoder_options: StreamEncoderOptions,
    ) -> Self {
        let options = now_playing.unwrap_or_else(|| NowPlayingOptions {
            default_display: Some(station_code.to_owned()),
            ..NowPlayingOptions::default()
        });
        EncoderManager {
            station_id,
            station_code: station_code.to_owned(),
            ffmpeg: ffmpeg_path.to_owned(),
            sources,
            encoder_options,
            runtime: Handle::current(),
            encoders: Mutex::default(),
            now_playing: Mutex::new(NowPlaying {
                exporter: NowPlayingExporter::new(options.clone()),
                options,
                display: None,
                current: None,
            }),
            status_changed: Arc::new(Event::new()),
            incident: Arc::new(Event::new()),
        }
    }

    /// Une seule source pour tous les encodeurs (outils, tests a un seul flux).
    pub fn with_source(
        station_id: i32,
        station_code: &str,
        ffmpeg_path: &str,
        source: Arc<dyn PcmSource>,
        now_playing: Option<NowPlayingOptions>,
    ) -> Self {
        let sources: SourceFactory = Arc::new(move |_| Arc::clone(&source));
        Self::new(
            station_id,
            station_code,
            ffmpeg_path,
            sources,
            now_playing,
            StreamEncoderOptions::default(),
        )
    }

    pub fn on_status_changed(&self, handler: impl Fn(&EncoderStatusDto) + Send + Sync + 'static) {
        self.status_changed.subscribe(handler);
    }

    /// Blocage d'un encodeur detecte hors connexion par son chien de garde (message pret a afficher) ; un flux connecte bloque passe, lui, par
    /// [`on_status_changed`](Self::on_status_changed).
    pub fn on_incident(&self, handler: impl Fn(&str) + Send + Sync + 'static) {
        self.incident.subscribe(handler);
    }

    pub fn current(&self) -> Option<NowPlayingDto> {
        lock(&self.now_playing).current.clone()
    }

    pub fn statuses(&self) -> Vec<EncoderStatusDto> {
        lock(&self.encoders).iter().map(|e| e.encoder.status()).collect()
    }

    pub fn configure_now_playing(&self, options: NowPlayingOptions) {
        let mut playing = lock(&self.now_playing);
        playing.exporter = NowPlayingExporter::new(options.clone());
        playing.options = options;
    }

    /// Aligne les encodeurs sur les profils : nouveaux demarres, disparus ou desactives arretes, modifies redemarres.
    pub async fn apply(&self, profiles: impl IntoIterator<Item = EncoderProfileDto>) {
        let wanted: Vec<_> = profiles.into_iter().filter(|p| p.is_enabled).collect();
        let (to_stop, to_start) = {
            let mut encoders = lock(&self.encoders);
            let to_stop = encoders.take_unwanted(&wanted);
            let known = |p: &EncoderProfileDto| encoders.iter().any(|e| e.profile.id == p.id);
            (to_stop, wanted.into_iter().filter(|p| !known(p)).collect::<Vec<_>>())
        };
        for entry in to_stop {
            tracing::info!("Encodeur {} arrete", entry.profile.name);
            entry.encoder.dispose().await;
        }
        for profile in to_start {
            self.start(profile);
        }
    }

    fn start(&self, profile: EncoderProfileDto) {
        let source = (self.sources)(&profile);
        let encoder = Arc::new(StreamEncoder::new(
            profile.clone(),
            &self.ffmpeg,
            source,
            self.encoder_options.clone(),
        ));
        let status_changed = Arc::clone(&self.status_changed);
        encoder.on_status_changed(move |status| status_changed.raise(status));
        let incident = Arc::clone(&self.incident);
        encoder.on_incident(move |message| incident.raise(message));
        let name = profile.name.clone();
        lock(&self.encoders).insert(Entry {
            profile,
            encoder: Arc::clone(&encoder),
        });
        if let Err(error) = encoder.start() {
            tracing::error!("Encodeur {name} : demarrage impossible : {}", io_message(&error));
            return;
        }
        let display = lock(&self.now_playing).display.clone();
        if let Some(display) = display {
            encoder.set_metadata(&display);
        }
        tracing::info!("Encodeur {name} demarre vers {}", encoder.status().target);
    }

    /// Depart d'un element a l'antenne : met a jour les flux et l'export si le type est autorise. Les titres partent tout de suite ; l'export se
    /// fait en tache de fond, rendue pour qui veut l'attendre (`None` : rien n'a change).
    pub fn set_now_playing(
        &self,
        kind: ItemKind,
        artist: &str,
        title: &str,
        duration_ms: i32,
        started_utc: DateTime,
    ) -> Option<JoinHandle<()>> {
        let (playing, export) = {
            let mut now = lock(&self.now_playing);
            let display = now_playing_formatter::display(&now.options, &self.station_code, kind, artist, title, duration_ms, started_utc)?;
            if now.display.as_ref() == Some(&display) {
                return None;
            }
            now.display = Some(display.clone());
            let playing = NowPlayingDto {
                station_id: self.station_id,
                station_code: self.station_code.clone(),
                started_at_utc: started_utc,
                kind,
                title: title.to_owned(),
                artist: artist.to_owned(),
                duration_ms,
                display,
            };
            now.current = Some(playing.clone());
            // Sous le verrou : les exports partent dans l'ordre des titres.
            let export = now.exporter.export(&playing);
            (playing, export)
        };
        let encoders: Vec<_> = lock(&self.encoders).iter().map(|e| Arc::clone(&e.encoder)).collect();
        for encoder in encoders {
            encoder.set_metadata(&playing.display);
        }
        Some(self.runtime.spawn(export.in_current_span()))
    }

    /// Arrete tous les encodeurs ensemble : aucune source ne reste connectee en silence le temps que les autres s'arretent (repli d'Icecast,
    /// ADR-0051).
    pub async fn dispose(&self) {
        let all = std::mem::take(&mut *lock(&self.encoders));
        let stopping: Vec<_> = all
            .entries
            .into_iter()
            .flatten()
            .map(|entry| self.runtime.spawn(async move { entry.encoder.dispose().await }.in_current_span()))
            .collect();
        for task in stopping {
            // Un arret qui a panique ne retient pas les autres.
            drop(task.await);
        }
    }
}
