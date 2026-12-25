//! Porte de `Encoders/StationEncoderRunner.cs`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use radio_audio::{AudioError, BusTap, MixBus};
use radio_automation::{EntryEvent, EntryEventKind, Subscription};
use radio_contracts::text::is_blank;
use radio_contracts::{DateTime, EncoderProfileDto, EncoderState, EncoderStatusDto, HealthStatus, IncidentDto};
use radio_server_encoders::processing::{SignalRouter, SignalRouterOptions};
use radio_server_encoders::{EncoderManager, NowPlayingOptions, PcmSource, SourceFactory, StreamEncoderOptions, TapPcmSource};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use super::encoder_profile_service::EncoderProfileService;
use crate::error::Result;
use crate::station_playout_service::{ServerAirState, StationPlayoutService};
use crate::support::{lock, spawn_blocking};

#[derive(Clone)]
pub struct StationEncoderOptions {
    /// Les profils et le titrage se relisent en base a ce rythme.
    pub reload_every: Duration,
    /// Reserve de la prise sur le bus d'antenne.
    pub tap_seconds: f64,
    pub encoder: StreamEncoderOptions,
    pub router: SignalRouterOptions,
}

impl Default for StationEncoderOptions {
    fn default() -> Self {
        StationEncoderOptions {
            reload_every: Duration::from_secs(60),
            tap_seconds: 4.0,
            encoder: StreamEncoderOptions::default(),
            router: SignalRouterOptions::default(),
        }
    }
}

/// Encodeurs d'une station cote serveur : prise de son sur le bus d'antenne, profils et titrage lus en base (puis relus), titre pousse au depart de chaque element quand
/// le serveur tient l'antenne, incidents d'antenne quand un flux tombe. En veille chaude le flux continue avec le silence du bus : les auditeurs restent connectes. La
/// prise du bus passe par un [`SignalRouter`] (ADR-0041) : chaque encodeur a sa propre prise, « traité » ou « brut » selon son profil ; sans Stereo Tool integre les deux
/// sont le bus, sans retard. Une sortie prend son point de montage au premier son du routeur (complement ADR-0051 du 2026-11-05) : [`start`](Self::start) n'attend pas ce
/// moment, et l'hote pose le retard et le niveau du traitement avant lui.
pub struct StationEncoderRunner {
    core: Arc<Core>,
    tap: Arc<BusTap>,
    router: Arc<SignalRouter>,
    reload_every: Duration,
    stop: CancellationToken,
    reloader: Mutex<Option<JoinHandle<()>>>,
    entries: Mutex<Option<Subscription>>,
}

struct Core {
    service: Arc<StationPlayoutService>,
    profiles: EncoderProfileService,
    manager: EncoderManager,
    /// Une mise en place des profils a la fois.
    applying: tokio::sync::Mutex<()>,
    closed: AtomicBool,
}

impl StationEncoderRunner {
    /// A creer dans un runtime tokio. Echoue si le bus n'accepte plus de prise.
    pub fn new(
        service: Arc<StationPlayoutService>,
        profiles: EncoderProfileService,
        ffmpeg_path: &str,
        on_air_bus: &MixBus,
        options: StationEncoderOptions,
    ) -> std::result::Result<Self, AudioError> {
        let tap = on_air_bus.add_tap("encodeurs", options.tap_seconds)?;
        let router = Arc::new(SignalRouter::new(Arc::new(TapPcmSource::new(Arc::clone(&tap))), options.router));
        let outlets = Arc::clone(&router);
        let sources: SourceFactory =
            Arc::new(move |p: &EncoderProfileDto| -> Arc<dyn PcmSource> { Arc::new(outlets.subscribe(p.signal_source, Some(&p.name))) });
        let manager = EncoderManager::new(
            service.station_id(),
            service.station_code(),
            ffmpeg_path,
            sources,
            None,
            options.encoder,
        );
        let (air, last) = (Arc::clone(&service), Mutex::new(HashMap::new()));
        manager.on_status_changed(move |status| on_status(&air, &last, status));
        // Blocage vu hors connexion par le chien de garde d'un encodeur (un flux connecte bloque passe par l'etat : « coupé », puis « rétabli »).
        let air = Arc::clone(&service);
        manager.on_incident(move |message| incident(&air, message.to_owned()));
        Ok(StationEncoderRunner {
            core: Arc::new(Core {
                service,
                profiles,
                manager,
                applying: tokio::sync::Mutex::new(()),
                closed: AtomicBool::new(false),
            }),
            tap,
            router,
            reload_every: options.reload_every,
            stop: CancellationToken::new(),
            reloader: Mutex::new(None),
            entries: Mutex::new(None),
        })
    }

    pub fn tap(&self) -> &Arc<BusTap> {
        &self.tap
    }

    /// Routeur entre la prise et les encodeurs ; le traitement Stereo Tool integre s'y rattache.
    pub fn router(&self) -> &Arc<SignalRouter> {
        &self.router
    }

    pub fn manager(&self) -> &EncoderManager {
        &self.core.manager
    }

    pub fn statuses(&self) -> Vec<EncoderStatusDto> {
        self.core.manager.statuses()
    }

    /// Ce qui ne va pas sur un flux, ecrit pour la sante et la ligne OnAir (complement ADR-0013 du 2026-10-08) : « icecast BLOQUÉ (aucun octet depuis 12 s, relance
    /// n° 1) », « icecast en reconnexion (…) » ; `None` quand il avance.
    pub fn problem(s: &EncoderStatusDto) -> Option<String> {
        let error = match &s.last_error {
            Some(error) if !is_blank(Some(error)) => format!(" ({error})"),
            _ => String::new(),
        };
        match (s.stalled_seconds, s.state) {
            (Some(seconds), _) => {
                let restarts = match s.restarts {
                    n if n > 0 => format!(", relance n° {n}"),
                    _ => String::new(),
                };
                Some(format!("{} BLOQUÉ (aucun octet depuis {seconds:.0} s{restarts})", s.name))
            }
            (None, EncoderState::Retrying) => Some(format!("{} en reconnexion{error}", s.name)),
            (None, EncoderState::Failed) => Some(format!("{} en panne{error}", s.name)),
            _ => None,
        }
    }

    /// Prises du routeur saturees : leur lecteur (la pompe d'un encodeur) ne lit plus.
    pub fn output_issues(&self) -> Vec<String> {
        let outputs = self.router.outputs();
        let issue = |o: &Arc<radio_server_encoders::processing::OutputState>| {
            format!(
                "prise « {} » saturée (aucune lecture depuis {} s, {} trames perdues)",
                o.name(),
                o.consumer_idle_ms() / 1000,
                o.dropped_frames()
            )
        };
        outputs.iter().filter(|o| o.is_overflowing()).map(issue).collect()
    }

    /// Sante « encodeurs » : degradee quand un flux est bloque, en reconnexion ou en panne, ou quand une prise du routeur deborde ; la puce TECHNIQUE OK du poste ne reste
    /// pas verte sur une sortie morte.
    pub fn health(&self) -> (HealthStatus, String) {
        let statuses = self.statuses();
        let ok = |s: &&EncoderStatusDto| s.state == EncoderState::Streaming && s.stalled_seconds.is_none();
        let mut parts = vec![format!("{}/{} flux connectés", statuses.iter().filter(ok).count(), statuses.len())];
        parts.extend(statuses.iter().filter_map(Self::problem));
        parts.extend(self.output_issues());
        let status = if parts.len() == 1 {
            HealthStatus::Ok
        } else {
            HealthStatus::Degraded
        };
        (status, parts.join(" ; "))
    }

    /// Partie « flux » de la ligne OnAir : un flux bloque est ecrit en clair.
    pub fn outputs_line(&self) -> String {
        let statuses = self.statuses();
        if statuses.is_empty() {
            return String::new();
        }
        let part = |s: &EncoderStatusDto| match s.stalled_seconds.and_then(|_| Self::problem(s)) {
            Some(problem) => problem,
            None if s.restarts > 0 => format!("{} {} {} ko ({} relance(s))", s.name, s.state, s.bytes_sent / 1024, s.restarts),
            None => format!("{} {} {} ko", s.name, s.state, s.bytes_sent / 1024),
        };
        let mut line = format!(" | flux : {}", statuses.iter().map(part).collect::<Vec<_>>().join(", "));
        if self.tap.dropped_blocks() > 0 {
            line += &format!(" (prise : {} blocs perdus)", self.tap.dropped_blocks());
        }
        for issue in self.output_issues() {
            line += " ; ";
            line += &issue;
        }
        line
    }

    pub async fn start(&self) -> Result<()> {
        self.router.start();
        self.reload().await?;
        // Lien faible : l'automation survit aux encodeurs.
        let core = Arc::downgrade(&self.core);
        let entries = self
            .core
            .service
            .engine()
            .entry_event()
            .subscribe(move |e| on_entry_event(&core, e));
        *lock(&self.entries) = Some(entries);
        let (core, stop, every) = (Arc::clone(&self.core), self.stop.clone(), self.reload_every);
        *lock(&self.reloader) = Some(tokio::spawn(
            async move {
                // L'arret coupe l'attente et la lecture en base, jamais la mise en place : un encodeur s'arrete en entier.
                let next = async || {
                    tokio::time::sleep(every).await;
                    core.read().await
                };
                while let Some(settings) = stop.run_until_cancelled(next()).await {
                    match settings {
                        Ok(settings) => core.apply(settings).await,
                        Err(error) => tracing::warn!("Profils d'encodeurs non recharges (base ?) : {error}"),
                    }
                }
            }
            .in_current_span(),
        ));
        Ok(())
    }

    pub async fn reload(&self) -> Result<()> {
        let settings = self.core.read().await?;
        self.core.apply(settings).await;
        Ok(())
    }

    /// Arret du service, juste apres le moteur (ADR-0051) : les connexions sources se ferment tout de suite, sans attendre les piges ni Stereo Tool. Le moteur arrete, le
    /// bus se tait : tant qu'une source reste connectee, Icecast garde les auditeurs dessus, en silence, au lieu de les passer au flux de secours.
    pub async fn close_outputs(&self) {
        let core = &self.core;
        core.closed.store(true, Ordering::Release);
        core.manager.dispose().await;
        // Une relecture en cours a pu en relancer : en C#, ces sources restaient connectees jusqu'a la fin de l'arret.
        let _applying = core.applying.lock().await;
        core.manager.dispose().await;
    }

    pub async fn dispose(&self) {
        self.stop.cancel();
        if let Some(entries) = lock(&self.entries).take() {
            self.core.service.engine().entry_event().unsubscribe(entries);
        }
        let reloader = lock(&self.reloader).take();
        if let Some(reloader) = reloader {
            _ = reloader.await;
        }
        self.close_outputs().await;
        // Attend le fil du routeur, deux secondes au plus : hors des threads du runtime.
        let router = Arc::clone(&self.router);
        if spawn_blocking(move || router.dispose()).await.is_err() {
            tracing::warn!("Arret du routeur : panne");
        }
    }
}

impl Drop for StationEncoderRunner {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

type Settings = (NowPlayingOptions, Vec<EncoderProfileDto>);

impl Core {
    async fn read(&self) -> Result<Settings> {
        let (station_id, code) = (self.service.station_id(), self.service.station_code());
        let now_playing = self.profiles.get_now_playing(station_id, code).await?;
        // Sorties relayees (ADR-0051) : le processus de secours les tient, le serveur ne les encode plus (une seule source par point de montage).
        Ok((now_playing, self.profiles.get_server_encoders(station_id).await?))
    }

    async fn apply(&self, (now_playing, profiles): Settings) {
        let _applying = self.applying.lock().await;
        if !self.closed.load(Ordering::Acquire) {
            self.manager.configure_now_playing(now_playing);
            self.manager.apply(profiles).await;
        }
    }
}

/// Sur le thread de l'antenne.
fn on_entry_event(core: &Weak<Core>, e: &EntryEvent) {
    let Some(core) = core.upgrade() else { return };
    if e.kind == EntryEventKind::Started && core.service.state() == ServerAirState::OnAir {
        let entry = &e.entry;
        let duration = entry.air_length().total_milliseconds() as i32;
        core.manager
            .set_now_playing(entry.kind, &entry.artist, &entry.title, duration, e.at_utc);
    }
}

fn on_status(service: &StationPlayoutService, last: &Mutex<HashMap<String, EncoderState>>, s: &EncoderStatusDto) {
    let previous = lock(last).insert(s.name.clone(), s.state);
    match (previous, s.state) {
        (Some(EncoderState::Streaming), EncoderState::Retrying) => {
            let error = s.last_error.as_deref().unwrap_or_default();
            incident(service, format!("Flux « {} » coupé ({}) : {error}", s.name, s.target));
        }
        (Some(EncoderState::Retrying), EncoderState::Streaming) => {
            incident(service, format!("Flux « {} » rétabli ({})", s.name, s.target));
        }
        _ => {}
    }
}

fn incident(service: &StationPlayoutService, message: String) {
    service.raise_incident(IncidentDto {
        at_utc: DateTime::utc_now(),
        kind: "encodeur".to_owned(),
        message,
        entry_id: None,
        source: "server".to_owned(),
    });
}
