//! Porte de `StationRuntime` (`StationRuntime.cs`) : ce que l'API voit d'une station que ce processus fait tourner.

use std::sync::Arc;

use radio_audio::mixing::{LevelMeter, SilenceDetector};
use radio_automation::Event;
use radio_automation::actions::ActionEngine;
use radio_contracts::{AudioLoggerStatusDto, DateTime, LoadedHourRegenerationDto, LoadedHourReloadDto, LockHolderKind, TimeZone};
use radio_server_core::actions::ServerActionHost;
use radio_server_core::encoders::{StationEncoderRunner, StereoToolService};
use radio_server_core::health::HealthMonitor;
use radio_server_core::scheduling::SchedulingError;
use radio_server_core::scheduling::auto_generation_service::{AutoGenerationService, AutoGenerationSignal};
use radio_server_core::scheduling::log_loader::{
    AirHeldBy, EditContext, LoadedHourFree, LoaderPlaylist, LogLoader, RegenerateRequest, ReloadRequest,
};
use radio_server_core::{CoreError, StationPlayoutService};
use radio_server_encoders::{AircheckCatalog, AudioLogger};

/// Port local de l'interface web de Stereo Tool ; `None` = pas d'interface en ce moment.
pub type UiPort = Arc<dyn Fn() -> Option<i32> + Send + Sync>;

/// Le service d'antenne (etat, verrou, battement), l'hote d'actions (insertion dans la playlist), le moteur d'actions (declencheurs REST et GPIO), les encodeurs, la
/// sante, le silence, le logger d'antenne et ses piges. Une instance par station a l'antenne ici ; les donnees des autres stations restent accessibles par la base.
pub struct StationRuntime {
    pub service: Arc<StationPlayoutService>,
    pub action_host: Arc<ServerActionHost>,
    pub actions: Option<Arc<ActionEngine>>,
    pub encoders: Option<Arc<StationEncoderRunner>>,
    pub health: Option<Arc<HealthMonitor>>,
    pub silence: Option<Arc<SilenceDetector>>,
    /// Vumetre du bus antenne (crete / RMS), pousse aux clients a 10 Hz.
    pub levels: Option<Arc<LevelMeter>>,
    /// Chargement des heures dans la playlist ; `None` sans chargement automatique.
    pub log: Option<StationLog>,
    /// Logger d'antenne (retention modifiable a chaud) ; `None` avec --no-logger.
    pub audio_logger: Option<Arc<AudioLogger>>,
    /// Catalogue des piges sur le disque ; `None` quand aucune racine de logger n'est connue.
    pub airchecks: Option<Arc<AircheckCatalog>>,
    /// Traitement Stereo Tool integre (ADR-0041) ; `None` avec --no-encoders.
    pub stereo_tool: Option<Arc<StereoToolService>>,
    /// Port de l'interface de Stereo Tool pour le mandataire ; `None` = celui du service.
    pub stereo_tool_ui_port: Option<UiPort>,
    /// Generation automatique de la programmation ; `None` avec --no-autogenerate.
    pub auto_generation: Option<Arc<AutoGenerationService>>,
    /// Echecs et horizon de la generation automatique, pour les alertes (ADR-0053).
    pub generation_signals: Arc<Event<(AutoGenerationSignal, String)>>,
}

impl StationRuntime {
    /// Une station reduite a son service ; le reste s'ajoute par les champs.
    pub fn new(service: Arc<StationPlayoutService>, action_host: Arc<ServerActionHost>) -> Self {
        StationRuntime {
            service,
            action_host,
            actions: None,
            encoders: None,
            health: None,
            silence: None,
            levels: None,
            log: None,
            audio_logger: None,
            airchecks: None,
            stereo_tool: None,
            stereo_tool_ui_port: None,
            auto_generation: None,
            generation_signals: Arc::default(),
        }
    }

    pub fn station_id(&self) -> i32 {
        self.service.station_id()
    }

    pub fn station_code(&self) -> &str {
        self.service.station_code()
    }

    pub fn audio_logger_status(&self) -> Option<AudioLoggerStatusDto> {
        self.audio_logger.as_ref().map(|logger| logger.status())
    }

    pub fn ui_port(&self) -> Option<i32> {
        match &self.stereo_tool_ui_port {
            Some(port) => port(),
            None => self.stereo_tool.as_ref()?.ui_port(),
        }
    }
}

/// Le chargement des heures dans la playlist de ce serveur, avec les reponses ecrites pour l'operateur.
#[derive(Clone)]
pub struct StationLog {
    loader: LogLoader,
    service: Arc<StationPlayoutService>,
    zone: TimeZone,
}

/// Reponse d'un chargement : accepte ou non, et ce qui s'affiche.
pub type LoadAnswer = (bool, String);

impl StationLog {
    pub fn new(loader: LogLoader, service: Arc<StationPlayoutService>, zone: TimeZone) -> Self {
        StationLog { loader, service, zone }
    }

    fn store(&self) -> Arc<dyn LoaderPlaylist> {
        Arc::clone(self.service.store()) as Arc<dyn LoaderPlaylist>
    }

    /// Bouton « Charger l'heure suivante » : la prochaine heure planifiee entre dans la playlist tout de suite (sinon vers H:45).
    pub async fn load_next_hour(&self) -> Result<LoadAnswer, CoreError> {
        let loaded = self
            .loader
            .load_next_hour(self.service.station_id(), &self.store(), DateTime::utc_now())
            .await?;
        let Some(hour) = loaded.hour_start_utc else {
            return Ok((
                false,
                "aucune heure planifiée dans les deux prochaines heures : générez d'abord la programmation".to_owned(),
            ));
        };
        let local = hour.in_zone(self.zone).naive().format("%H:%M");
        Ok((
            true,
            match loaded.added {
                0 => format!("heure {local} déjà chargée"),
                added => format!("heure {local} chargée dans la playlist ({added} élément(s))"),
            },
        ))
    }

    /// « Charger une heure » (contrat 1.16) : l'heure en cours remplace ce qui reste a venir, une autre part en suivant.
    pub async fn load_hour(&self, hour_utc: DateTime, at_current_time: bool) -> Result<LoadAnswer, CoreError> {
        let now = DateTime::utc_now();
        let loaded = self
            .loader
            .load_hour(self.service.station_id(), &self.store(), hour_utc, now, at_current_time)
            .await?;
        let local = format!("{:02}h", hour_utc.in_zone(self.zone).hour());
        if !loaded.ok {
            return Ok((false, format!("heure {local} : {}", loaded.refusal.unwrap_or_default())));
        }
        let mut answer = if at_current_time {
            let expired = match loaded.expired {
                0 => String::new(),
                n => format!(", {n} expiré(s)"),
            };
            format!("heure {local} calée sur l'heure : {} élément(s) à jouer{expired}", loaded.added)
        } else {
            format!("heure {local} chargée en entier ({} élément(s))", loaded.added)
        };
        if loaded.replaced > 0 {
            answer += &format!(" ; {} élément(s) à venir remplacé(s)", loaded.replaced);
        }
        Ok((true, answer))
    }

    /// Heures a venir retirees par « Vider la playlist », rendues au chargement automatique ; rend leur nombre.
    pub async fn release_hours(&self, hours: impl IntoIterator<Item = DateTime>) -> Result<usize, CoreError> {
        self.loader
            .release_removed_hours(self.service.station_id(), &self.store(), hours, DateTime::utc_now())
            .await
    }

    /// « Régénérer la suite » d'une heure chargee (contrat 1.26) ; refus si un studio local prend l'antenne pendant le tirage. `air_held_by` est pose ici.
    pub async fn regenerate_loaded_hour(
        &self,
        hour_utc: DateTime,
        mut request: RegenerateRequest,
    ) -> Result<LoadedHourRegenerationDto, SchedulingError> {
        request.air_held_by = Some(self.studio_on_air());
        let now: radio_server_encoders::UtcNow = Arc::new(DateTime::utc_now);
        self.loader
            .regenerate_loaded_hour(self.service.station_id(), &self.store(), hour_utc, &now, &request)
            .await
    }

    /// « Recharger l'heure » (contrat 1.35) : la playlist de ce serveur rapprochee du log. `air_held_by` est pose ici.
    pub async fn reload_loaded_hour(&self, hour_utc: DateTime, mut request: ReloadRequest) -> Result<LoadedHourReloadDto, CoreError> {
        request.air_held_by = Some(self.studio_on_air());
        let now: radio_server_encoders::UtcNow = Arc::new(DateTime::utc_now);
        self.loader
            .reload_loaded_hour(self.service.station_id(), &self.store(), hour_utc, &now, &request)
            .await
    }

    /// Heure libre sur une heure deja chargee (contrat 1.31) ; refus ecrit quand un studio local tient l'antenne : sa playlist est sur son poste.
    pub async fn set_loaded_hour_free(
        &self,
        hour_utc: DateTime,
        is_free: bool,
        by: Option<&str>,
        from: Option<&str>,
    ) -> Result<LoadedHourFree, CoreError> {
        if let Some(studio) = studio_holding(&self.service).await? {
            return Ok(LoadedHourFree {
                ok: false,
                refusal: Some(format!(
                    "l'antenne est tenue par le studio « {studio} » : sa playlist d'antenne est sur son poste, le serveur ne peut pas y marquer l'heure. Rendez \
                     l'antenne au serveur, puis réessayez."
                )),
                retimed: 0,
            });
        }
        let engine = Arc::clone(self.service.engine());
        let context: EditContext = Arc::new(move || engine.edit_context());
        let now: radio_server_encoders::UtcNow = Arc::new(DateTime::utc_now);
        self.loader
            .set_loaded_hour_free(
                self.service.station_id(),
                &self.store(),
                hour_utc,
                is_free,
                &now,
                Some(&context),
                by,
                from,
            )
            .await
    }

    fn studio_on_air(&self) -> AirHeldBy {
        let service = Arc::clone(&self.service);
        Arc::new(move || {
            let service = Arc::clone(&service);
            Box::pin(async move { studio_holding(&service).await })
        })
    }
}

/// Nom du studio local qui tient l'antenne maintenant.
pub(crate) async fn studio_holding(service: &StationPlayoutService) -> Result<Option<String>, CoreError> {
    let lock = service.locks().get(service.station_id()).await?;
    let held = lock.is_held_at(DateTime::utc_now()) && lock.holder_kind == LockHolderKind::Client;
    Ok(held.then(|| lock.holder_name.unwrap_or_else(|| "?".to_owned())))
}
