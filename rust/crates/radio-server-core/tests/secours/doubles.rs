//! Porte de `SecoursTestDoubles.cs` : faux encodeur, faux moteur, faux relais, faux statut d'Icecast.

use std::sync::{Arc, Mutex};

use radio_audio::{AudioFormat, TimeSpan};
use radio_automation::{DateTimeSpans, EntryStatus, Event, PlaylistEntry};
use radio_contracts::{
    CuePointsDto, DateTime, EncoderProfileDto, EncoderSignalSource, EncoderState, EncoderStatusDto, LockHolderKind, MetadataMode,
    StreamCodec, StreamServerKind, TimeZone,
};
use radio_server_core::secours::{
    IcecastStatusSample, LineStarted, SecoursFactory, SecoursLive, SecoursLogHour, SecoursOutput, SecoursPlan, SecoursPlayout,
    SecoursStationInfo, SourceMonitor,
};
use radio_server_core::{CoreError, Result};
use radio_server_encoders::{BoxFuture, NowPlayingOptions, PcmSource, Relay, TonePcmSource};

/// Ce qu'on a demande a un faux.
#[derive(Default)]
struct Asked {
    started: bool,
    disposed: bool,
    titles: Vec<String>,
}

fn status_of(profile: &EncoderProfileDto, state: EncoderState, last_title: Option<String>) -> EncoderStatusDto {
    EncoderStatusDto {
        name: profile.name.clone(),
        state,
        target: profile.mount.clone(),
        format: "faux".into(),
        last_metadata: last_title,
        ..Default::default()
    }
}

/// Meme objet, sans comparer les tables de methodes.
pub fn same(a: &Arc<dyn PcmSource>, b: &Arc<dyn PcmSource>) -> bool {
    std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
}

pub struct FakeOutput {
    profile: EncoderProfileDto,
    fails: bool,
    asked: Mutex<Asked>,
    source: Mutex<Option<Arc<dyn PcmSource>>>,
}

impl FakeOutput {
    pub fn started(&self) -> bool {
        self.asked.lock().unwrap().started
    }

    pub fn disposed(&self) -> bool {
        self.asked.lock().unwrap().disposed
    }

    pub fn titles(&self) -> Vec<String> {
        self.asked.lock().unwrap().titles.clone()
    }

    pub fn source(&self) -> Option<Arc<dyn PcmSource>> {
        self.source.lock().unwrap().clone()
    }
}

impl SecoursOutput for FakeOutput {
    fn profile(&self) -> &EncoderProfileDto {
        &self.profile
    }

    fn status(&self) -> EncoderStatusDto {
        let asked = self.asked.lock().unwrap();
        let state = if asked.started {
            EncoderState::Streaming
        } else {
            EncoderState::Stopped
        };
        status_of(&self.profile, state, asked.titles.last().cloned())
    }

    fn start(&self) -> Result<()> {
        if self.fails {
            return Err(CoreError::InvalidOperation("ffmpeg introuvable".into()));
        }
        self.asked.lock().unwrap().started = true;
        Ok(())
    }

    fn attach(&self, source: Option<Arc<dyn PcmSource>>) {
        *self.source.lock().unwrap() = source;
    }

    fn set_metadata(&self, song: &str) {
        self.asked.lock().unwrap().titles.push(song.to_owned());
    }

    fn dispose(&self) -> BoxFuture<'_, ()> {
        self.asked.lock().unwrap().disposed = true;
        Box::pin(async {})
    }
}

/// L'etat de la base au depart.
type Given = (Arc<SecoursLive>, Option<Arc<SecoursPlan>>);

/// Faux moteur : ce qu'on lui a donne a jouer, et de quoi lever un depart de ligne.
pub struct FakePlayout {
    line_started: Event<LineStarted>,
    pcm: Arc<dyn PcmSource>,
    on_air: Mutex<Option<LineStarted>>,
    started_with: Mutex<Option<Given>>,
    added: Mutex<Vec<Vec<SecoursLogHour>>>,
    faded: Mutex<Option<TimeSpan>>,
    disposed: Mutex<bool>,
}

impl FakePlayout {
    fn new() -> Self {
        FakePlayout {
            line_started: Event::default(),
            pcm: Arc::new(TonePcmSource::new(AudioFormat::STUDIO48)),
            on_air: Mutex::default(),
            started_with: Mutex::default(),
            added: Mutex::default(),
            faded: Mutex::default(),
            disposed: Mutex::default(),
        }
    }

    pub fn started_with(&self) -> Arc<SecoursLive> {
        self.started_with.lock().unwrap().as_ref().expect("moteur lance").0.clone()
    }

    pub fn started_plan(&self) -> Option<Arc<SecoursPlan>> {
        self.started_with.lock().unwrap().as_ref().expect("moteur lance").1.clone()
    }

    pub fn added(&self) -> Vec<Vec<SecoursLogHour>> {
        self.added.lock().unwrap().clone()
    }

    pub fn faded(&self) -> Option<TimeSpan> {
        *self.faded.lock().unwrap()
    }

    pub fn disposed(&self) -> bool {
        *self.disposed.lock().unwrap()
    }

    pub fn raise_line(&self, entry: PlaylistEntry, position: TimeSpan) {
        let line = LineStarted { entry, position };
        *self.on_air.lock().unwrap() = Some(line.clone());
        self.line_started.raise(&line);
    }
}

impl SecoursPlayout for FakePlayout {
    fn line_started(&self) -> &Event<LineStarted> {
        &self.line_started
    }

    fn pcm(&self) -> Arc<dyn PcmSource> {
        Arc::clone(&self.pcm)
    }

    fn current(&self) -> Option<PlaylistEntry> {
        self.on_air.lock().unwrap().as_ref().map(|l| l.entry.clone())
    }

    fn position(&self) -> TimeSpan {
        self.on_air.lock().unwrap().as_ref().map_or(TimeSpan::ZERO, |l| l.position)
    }

    fn start(&self, live: &Arc<SecoursLive>, plan: Option<&Arc<SecoursPlan>>) -> Result<()> {
        *self.started_with.lock().unwrap() = Some((Arc::clone(live), plan.cloned()));
        Ok(())
    }

    fn add_hours(&self, hours: &[SecoursLogHour]) {
        self.added.lock().unwrap().push(hours.to_vec());
    }

    fn fade_out(&self, fade: TimeSpan) {
        *self.faded.lock().unwrap() = Some(fade);
    }

    fn dispose(&self) -> BoxFuture<'_, ()> {
        *self.disposed.lock().unwrap() = true;
        Box::pin(async {})
    }
}

pub struct FakeRelay {
    target: EncoderProfileDto,
    pub url: String,
    asked: Mutex<Asked>,
}

impl FakeRelay {
    pub fn started(&self) -> bool {
        self.asked.lock().unwrap().started
    }

    pub fn disposed(&self) -> bool {
        self.asked.lock().unwrap().disposed
    }

    pub fn titles(&self) -> Vec<String> {
        self.asked.lock().unwrap().titles.clone()
    }
}

impl Relay for FakeRelay {
    fn target(&self) -> &EncoderProfileDto {
        &self.target
    }

    fn status(&self) -> EncoderStatusDto {
        status_of(&self.target, EncoderState::Streaming, self.titles().pop())
    }

    fn start(&self) {
        self.asked.lock().unwrap().started = true;
    }

    fn set_metadata(&self, song: &str) {
        self.asked.lock().unwrap().titles.push(song.to_owned());
    }

    fn dispose(&self) -> BoxFuture<'_, ()> {
        self.asked.lock().unwrap().disposed = true;
        Box::pin(async {})
    }
}

/// Cree des faux et les garde. `real_playout` : un vrai moteur a la place du faux.
#[derive(Default)]
pub struct FakeFactory {
    outputs: Mutex<Vec<Arc<FakeOutput>>>,
    playouts: Mutex<Vec<Arc<FakePlayout>>>,
    relays: Mutex<Vec<Arc<FakeRelay>>>,
    pub output_fails: std::sync::atomic::AtomicBool,
    real_playout: Option<Arc<dyn SecoursFactory>>,
}

impl FakeFactory {
    /// Faux encodeur et faux relais, vrai moteur.
    pub fn with_playout(real: Arc<dyn SecoursFactory>) -> Self {
        FakeFactory {
            real_playout: Some(real),
            ..Default::default()
        }
    }

    pub fn outputs(&self) -> Vec<Arc<FakeOutput>> {
        self.outputs.lock().unwrap().clone()
    }

    pub fn playouts(&self) -> Vec<Arc<FakePlayout>> {
        self.playouts.lock().unwrap().clone()
    }

    pub fn relays(&self) -> Vec<Arc<FakeRelay>> {
        self.relays.lock().unwrap().clone()
    }

    #[track_caller]
    pub fn output(&self) -> Arc<FakeOutput> {
        let outputs = self.outputs();
        assert_eq!(outputs.len(), 1, "un seul encodeur");
        outputs[0].clone()
    }

    #[track_caller]
    pub fn playout(&self) -> Arc<FakePlayout> {
        let playouts = self.playouts();
        assert_eq!(playouts.len(), 1, "un seul moteur");
        playouts[0].clone()
    }

    #[track_caller]
    pub fn relay(&self) -> Arc<FakeRelay> {
        let relays = self.relays();
        assert_eq!(relays.len(), 1, "un seul relais");
        relays[0].clone()
    }
}

impl SecoursFactory for FakeFactory {
    fn create_output(&self, _: &SecoursStationInfo, secours_profile: EncoderProfileDto) -> Arc<dyn SecoursOutput> {
        let output = Arc::new(FakeOutput {
            profile: secours_profile,
            fails: self.output_fails.load(std::sync::atomic::Ordering::SeqCst),
            asked: Mutex::default(),
            source: Mutex::default(),
        });
        self.outputs.lock().unwrap().push(output.clone());
        output
    }

    fn create_playout(&self, station: &SecoursStationInfo) -> Result<Arc<dyn SecoursPlayout>> {
        if let Some(real) = &self.real_playout {
            return real.create_playout(station);
        }
        let playout = Arc::new(FakePlayout::new());
        self.playouts.lock().unwrap().push(playout.clone());
        Ok(playout)
    }

    fn create_relay(&self, _: &SecoursStationInfo, target: EncoderProfileDto, input_url: &str) -> Arc<dyn Relay> {
        let relay = Arc::new(FakeRelay {
            target,
            url: input_url.to_owned(),
            asked: Mutex::default(),
        });
        self.relays.lock().unwrap().push(relay.clone());
        relay
    }
}

/// Faux statut d'Icecast : le test dit ce que voit le sondage.
pub struct FakeMonitor(Mutex<IcecastStatusSample>);

impl FakeMonitor {
    /// `None` : Icecast ne repond pas.
    pub fn new(mounts: Option<&[&str]>) -> Arc<Self> {
        let now = DateTime::utc_now();
        let sample = mounts.map_or_else(
            || IcecastStatusSample::unreachable(now, None),
            |mounts| IcecastStatusSample::with(now, mounts),
        );
        Arc::new(FakeMonitor(Mutex::new(sample)))
    }

    pub fn source_on(&self, mounts: &[&str]) {
        *self.0.lock().unwrap() = IcecastStatusSample::with(DateTime::utc_now(), mounts);
    }
}

impl SourceMonitor for FakeMonitor {
    fn latest(&self, _host: &str, _port: i32) -> IcecastStatusSample {
        self.0.lock().unwrap().clone()
    }
}

pub fn info() -> SecoursStationInfo {
    info_of(7)
}

pub fn info_of(station_id: i32) -> SecoursStationInfo {
    SecoursStationInfo {
        id: station_id,
        code: "RADIO".into(),
        name: "Ma radio".into(),
        time_zone: TimeZone::UTC,
    }
}

/// Sortie vers l'Icecast local.
pub fn local() -> EncoderProfileDto {
    EncoderProfileDto {
        id: 1,
        station_id: 7,
        name: "web".into(),
        is_enabled: true,
        server_kind: StreamServerKind::Icecast2,
        host: "icecast-local".into(),
        port: 8000,
        mount: "/radio".into(),
        user: "source".into(),
        password: "motdepasse".into(),
        codec: StreamCodec::Mp3,
        bitrate_kbps: 128,
        sample_rate: 48_000,
        channels: 2,
        stream_name: Some("Ma radio".into()),
        description: None,
        genre: None,
        url: None,
        is_public: true,
        metadata_mode: MetadataMode::Delayed,
        metadata_delay_seconds: 8,
        processor_command: None,
        extra_ffmpeg_args: None,
        metadata_mount: None,
        signal_source: EncoderSignalSource::Processed,
    }
}

/// Sortie vers un prestataire.
pub fn external() -> EncoderProfileDto {
    EncoderProfileDto {
        id: 2,
        name: "externe".into(),
        host: "flux.example.org".into(),
        mount: "/flux".into(),
        password: "autre".into(),
        metadata_mode: MetadataMode::Immediate,
        metadata_delay_seconds: 0,
        ..local()
    }
}

/// Ligne a l'antenne depuis `position_seconds`, segue 500 ms avant la fin.
pub fn on_air(now: DateTime, title: &str, ms: i32, position_seconds: f64) -> PlaylistEntry {
    let started = Some(now.minus(TimeSpan::from_secs_f64(position_seconds)));
    PlaylistEntry {
        status: EntryStatus::Playing,
        started_at_utc: started,
        air_anchor_utc: started,
        ..next(title, 10, ms)
    }
}

pub fn next(title: &str, id: i64, ms: i32) -> PlaylistEntry {
    PlaylistEntry {
        id,
        title: title.into(),
        artist: "Artiste".into(),
        file_path: format!("const:0.3:{}", i64::from(ms) * 48),
        duration_ms: ms,
        cues: CuePointsDto {
            cue_out_ms: Some(ms),
            segue_ms: Some(ms - 500),
            fade_out_ms: Some(300),
            ..Default::default()
        },
        fade_out_ms: 300,
        ..Default::default()
    }
}

pub fn live_of(now: DateTime, lines: Vec<PlaylistEntry>) -> SecoursLive {
    SecoursLive {
        lines,
        profiles: vec![local()],
        relays: Default::default(),
        lock_kind: LockHolderKind::None,
        lock_holder: None,
        lock_until_utc: None,
        read_at_utc: now,
    }
}

/// « A » a l'antenne, puis « B ».
pub fn live(now: DateTime) -> SecoursLive {
    live_of(now, vec![on_air(now, "A", 200_000, 30.0), next("B", 11, 200_000)])
}

pub fn plan(now: DateTime, hours: Vec<SecoursLogHour>) -> SecoursPlan {
    SecoursPlan {
        now_playing: NowPlayingOptions::default(),
        hours,
        read_at_utc: now,
        free_hours: Vec::new(),
    }
}

pub fn log_hour(hour_start_utc: DateTime, title: &str, ms: i32) -> SecoursLogHour {
    SecoursLogHour {
        hour_start_utc,
        entries: vec![next(title, 0, ms)],
        is_free: false,
    }
}
