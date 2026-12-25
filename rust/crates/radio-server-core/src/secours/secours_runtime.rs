use std::sync::{Arc, Mutex};

use radio_audio::mixing::{DspChain, DspStage, GainStage, SoftLimiterStage};
use radio_audio::{AudioApi, AudioEngine, AudioError, AudioOutputSettings, FfmpegDecoderFactory, MixBus, NullAudioBackend, TimeSpan};
use radio_automation::{
    AutomationEngine, AutomationOptions, Clock, DateTimeSpans, EntryEventKind, EntryRef, Event, PlaylistEntry, PlayoutMode,
};
use radio_contracts::{EncoderProfileDto, EncoderStatusDto};
use radio_server_encoders::{BoxFuture, PcmSource, Relay, StreamEncoder, StreamEncoderOptions, StreamRelay, TapPcmSource};

use super::secours_model::{
    LineStarted, SecoursFactory, SecoursLive, SecoursLogHour, SecoursOptions, SecoursOutput, SecoursPlan, SecoursPlayout,
    SecoursStationInfo, SwitchablePcmSource,
};
use super::secours_playlist::SecoursPlaylist;
use crate::error::{CoreError, Result};
use crate::support::{lock, spawn_blocking};

fn audio_error(error: AudioError) -> CoreError {
    CoreError::invalid(error.to_string())
}

/// L'encodeur permanent : le [`StreamEncoder`] des sorties du serveur (chiens de garde, reconnexion, titres), sur une source commutable.
pub struct StreamSecoursOutput {
    encoder: StreamEncoder,
    source: Arc<SwitchablePcmSource>,
}

impl StreamSecoursOutput {
    /// Dans un runtime tokio.
    pub fn new(profile: EncoderProfileDto, options: &SecoursOptions) -> Self {
        let source = Arc::new(SwitchablePcmSource::new(options.format()));
        // Une source de secours ne doit pas attendre une minute pour revenir : c'est elle qui doit etre la quand la source principale tombe.
        let encoder = options.encoder.clone().unwrap_or_else(|| StreamEncoderOptions {
            max_backoff: TimeSpan::from_secs(5),
            ..Default::default()
        });
        StreamSecoursOutput {
            encoder: StreamEncoder::new(profile, &options.ffmpeg_path, Arc::clone(&source) as Arc<dyn PcmSource>, encoder),
            source,
        }
    }
}

impl SecoursOutput for StreamSecoursOutput {
    fn profile(&self) -> &EncoderProfileDto {
        self.encoder.profile()
    }

    fn status(&self) -> EncoderStatusDto {
        self.encoder.status()
    }

    fn start(&self) -> Result<()> {
        Ok(self.encoder.start()?)
    }

    fn attach(&self, source: Option<Arc<dyn PcmSource>>) {
        self.source.attach(source);
    }

    fn set_metadata(&self, song: &str) {
        self.encoder.set_metadata(song);
    }

    fn dispose(&self) -> BoxFuture<'_, ()> {
        Box::pin(self.encoder.dispose())
    }
}

/// Le moteur du secours le temps d'une coupure : le moteur d'antenne du serveur ([`AutomationEngine`], [`AudioEngine`] a horloge logicielle), sur une playlist en memoire
/// copiee de l'instantane. La reprise est [`AutomationEngine::resume_after_restart`], celle du serveur (complement ADR-0008 du 2026-10-03) : position = cue-in +
/// (maintenant - ancre), memes refus (fin trop proche, heure fixe passee, fichier absent), meme suite ; reperes, gain, segues, voix posees et heures fixes sont ceux du
/// moteur. Aucun abonne n'ecrit quoi que ce soit : ni `PlaylistStore`, ni as-run, ni incident. Sans executeur, une ligne Commande est sautee (une action de la grille ne
/// part pas du secours) ; sans bouche-trou, un trou reste un silence ; sans rendu, des extraits a venir sont sautes.
pub struct StreamSecoursPlayout {
    station: SecoursStationInfo,
    options: Arc<SecoursOptions>,
    clock: Arc<dyn Clock>,
    audio: Arc<AudioEngine>,
    bus: Arc<MixBus>,
    pcm: Arc<TapPcmSource>,
    lines: SecoursPlaylist,
    line_started: Arc<Event<LineStarted>>,
    engine: Mutex<Option<Arc<AutomationEngine>>>,
}

impl StreamSecoursPlayout {
    pub fn new(station: SecoursStationInfo, options: Arc<SecoursOptions>, clock: Arc<dyn Clock>) -> Result<Self> {
        let format = options.format();
        let decoders = options
            .decoders
            .clone()
            .unwrap_or_else(|| Arc::new(FfmpegDecoderFactory::new(&options.ffmpeg_path)));
        let audio = AudioEngine::new(format, Arc::new(NullAudioBackend::new()), decoders, options.engine).map_err(audio_error)?;
        let bus = audio.create_bus("SECOURS").map_err(audio_error)?;
        if options.gain_db != 0.0 {
            let stages: [Arc<dyn DspStage>; 2] = [
                Arc::new(GainStage::new(options.gain_db)),
                Arc::new(SoftLimiterStage::new(-1.0, SoftLimiterStage::DEFAULT_RELEASE_MS)),
            ];
            bus.set_dsp(Some(Arc::new(DspChain::new(stages))));
        }
        let pcm = TapPcmSource::new(bus.add_tap("secours", 4.0).map_err(audio_error)?);
        audio
            .open_output(&bus, &AudioOutputSettings::new(AudioApi::Null, None, format, 20))
            .map_err(audio_error)?;
        Ok(StreamSecoursPlayout {
            station,
            options,
            clock,
            audio: Arc::new(audio),
            bus,
            pcm: Arc::new(pcm),
            lines: SecoursPlaylist::default(),
            line_started: Arc::default(),
            engine: Mutex::new(None),
        })
    }

    fn engine(&self) -> Option<Arc<AutomationEngine>> {
        lock(&self.engine).clone()
    }
}

impl SecoursPlayout for StreamSecoursPlayout {
    fn line_started(&self) -> &Event<LineStarted> {
        &self.line_started
    }

    fn pcm(&self) -> Arc<dyn PcmSource> {
        Arc::clone(&self.pcm) as Arc<dyn PcmSource>
    }

    fn current(&self) -> Option<PlaylistEntry> {
        self.engine()?.current().as_ref().map(EntryRef::snapshot)
    }

    fn position(&self) -> TimeSpan {
        self.engine().map_or(TimeSpan::ZERO, |engine| engine.current_position())
    }

    /// Playlist de l'instantane ([`SecoursPlaylist`]), puis reprise : l'ordre est pose avant le demarrage de la boucle, rien ne part avant lui.
    fn start(&self, live: &Arc<SecoursLive>, plan: Option<&Arc<SecoursPlan>>) -> Result<()> {
        self.lines.start(live, plan.map(|plan| &**plan), self.clock.utc_now());
        // La suite ne prend jamais d'avance sur la fin de la ligne (complement ADR-0051 du 2026-11-08) : le serveur de retour la reprend la ou elle en est, cale sur le
        // segue de cette ligne ; une avance prise ici serait reentendue au retour.
        let engine = Arc::new(AutomationEngine::new(
            Arc::clone(&self.audio),
            Arc::clone(&self.bus),
            Arc::clone(self.lines.playlist()),
            Arc::clone(&self.clock),
            AutomationOptions {
                check_files_exist: self.options.check_files_exist,
                time_zone: self.station.time_zone,
                restart_minimum: self.options.restart_resume_minimum,
                ..Default::default()
            },
        ));
        let line_started = Arc::clone(&self.line_started);
        engine.entry_event().subscribe(move |e| {
            if e.kind != EntryEventKind::Started {
                return;
            }
            let anchor = e.entry.air_anchor_utc.unwrap_or(e.at_utc);
            line_started.raise(&LineStarted {
                entry: e.entry.clone(),
                position: e.at_utc.since(anchor).max(TimeSpan::ZERO),
            });
        });
        engine.resume_after_restart(None, Some(TimeSpan::from_millis(300)), true);
        *lock(&self.engine) = Some(Arc::clone(&engine));
        engine.start().map_err(audio_error)
    }

    fn add_hours(&self, hours: &[SecoursLogHour]) {
        self.lines.add_hours(hours, self.clock.utc_now());
    }

    /// LIVE d'abord, sinon l'AUTO lancerait la ligne suivante a la fin du fondu.
    fn fade_out(&self, fade: TimeSpan) {
        if let Some(engine) = self.engine() {
            engine.set_mode(PlayoutMode::Live);
            engine.fade_current(Some(fade));
        }
    }

    fn dispose(&self) -> BoxFuture<'_, ()> {
        let engine = lock(&self.engine).take();
        let audio = Arc::clone(&self.audio);
        Box::pin(async move {
            let stopped = spawn_blocking(move || {
                if let Some(engine) = engine {
                    engine.stop();
                }
                audio.dispose();
            });
            if let Err(error) = stopped.await {
                tracing::warn!("Arret du moteur de secours : {error}");
            }
        })
    }
}

/// Les vrais composants du secours. Dans un runtime tokio.
pub struct StreamSecoursFactory {
    options: Arc<SecoursOptions>,
    clock: Arc<dyn Clock>,
}

impl StreamSecoursFactory {
    pub fn new(options: Arc<SecoursOptions>, clock: Arc<dyn Clock>) -> Self {
        StreamSecoursFactory { options, clock }
    }
}

impl SecoursFactory for StreamSecoursFactory {
    fn create_output(&self, _station: &SecoursStationInfo, secours_profile: EncoderProfileDto) -> Arc<dyn SecoursOutput> {
        Arc::new(StreamSecoursOutput::new(secours_profile, &self.options))
    }

    fn create_playout(&self, station: &SecoursStationInfo) -> Result<Arc<dyn SecoursPlayout>> {
        let playout = StreamSecoursPlayout::new(station.clone(), Arc::clone(&self.options), Arc::clone(&self.clock))?;
        Ok(Arc::new(playout))
    }

    fn create_relay(&self, _station: &SecoursStationInfo, target: EncoderProfileDto, input_url: &str) -> Arc<dyn Relay> {
        Arc::new(StreamRelay::new(
            target,
            input_url,
            &self.options.ffmpeg_path,
            self.options.relay.clone(),
        ))
    }
}
