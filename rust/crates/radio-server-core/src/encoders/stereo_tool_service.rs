//! Porte de `Encoders/StereoToolService.cs`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use radio_contracts::text::{eq_ignore_case, fixed, parse_int};
use radio_contracts::{DateTime, IncidentDto, ProcessingState, StereoToolStatusDto, StereoToolStsDto, StereoToolStsUploadResultDto, json};
use radio_server_data::{DbError, RadioDb, ServerSettingsStore};
use radio_server_encoders::processing::{
    SignalRouter, StereoToolEngine, StereoToolEngineOptions, StereoToolIncident, StereoToolLatencyMeasured, StereoToolLaunch,
};
use tokio::io::AsyncRead;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use super::{LicenceInfo, StereoToolStore, stereo_tool_settings};
use crate::error::Result;
use crate::support::{Event, full_text_path, lock, spawn_blocking};

mod files {
    use radio_contracts::{DateTime, StereoToolStatusDto, record};

    record! {
        pub struct StatusFile {
            pub written_at_utc: DateTime,
            pub station: String,
            pub status: StereoToolStatusDto,
        }
    }
}

/// Reglages de demarrage du traitement integre (valeurs par defaut = image Docker : binaire sous /opt/stereotool).
#[derive(Debug, Clone)]
pub struct StereoToolServiceOptions {
    /// Racine des fichiers ([`StereoToolStore::default_root`]).
    pub state_root: PathBuf,
    /// RADIO_STEREOTOOL_CMD : non vide, il active le traitement integre et donne le chemin du binaire.
    pub env_command: Option<String>,
    pub default_command: String,
    pub default_web_port: i32,
    /// -l de stereo_tool_cmd ; 0 = non passe (complement ADR-0041 du 2026-10-03 : -l soupconne d'ajouter du silence quand l'entree arrive en retard).
    pub default_low_latency: i32,
    /// Retard commun du traite et du brut (ms), borne a 100 – 5000.
    pub default_delay_ms: i32,
    /// Priorite visee pour Stereo Tool sous Linux (le moteur d'antenne passe devant ; complement ADR-0040 du 2026-09-29).
    pub nice_target: Option<i32>,
    pub poll_every: Duration,
    pub engine: StereoToolEngineOptions,
}

impl StereoToolServiceOptions {
    pub fn new(state_root: impl Into<PathBuf>) -> Self {
        StereoToolServiceOptions {
            state_root: state_root.into(),
            env_command: None,
            default_command: "/opt/stereotool/stereo_tool_cmd".to_owned(),
            default_web_port: 8091,
            default_low_latency: 0,
            default_delay_ms: 2000,
            nice_target: Some(5),
            poll_every: Duration::from_secs(2),
            engine: StereoToolEngineOptions::default(),
        }
    }

    fn env_command(&self) -> Option<&str> {
        self.env_command.as_deref().map(str::trim).filter(|c| !c.is_empty())
    }
}

/// Traitement Stereo Tool integre d'une station (ADR-0041), cote serveur : reglages en base (actif, chemin, port de l'interface web, retard, bypass
/// persiste), preset et licence en fichiers ([`StereoToolStore`]), superviseur ([`StereoToolEngine`]) sur le routeur des encodeurs. Relu toutes les 2 s :
/// un bypass ou un preset pose par la ligne de commande s'applique sans redemarrer le serveur. Incidents d'antenne (« traitement ») sur panne et retour ;
/// etat pour l'API, le WebSocket, la ligne d'etat du journal et status.json.
///
/// Se cree dans un runtime tokio : l'enregistrement d'une latence mesuree par le superviseur (un thread) y tourne.
pub struct StereoToolService {
    inner: Arc<Inner>,
    poller: Mutex<Option<JoinHandle<()>>>,
}

type RaiseIncident = Arc<dyn Fn(IncidentDto) + Send + Sync>;

struct Inner {
    station_id: i32,
    station_code: String,
    settings: ServerSettingsStore,
    options: StereoToolServiceOptions,
    raise_incident: Option<RaiseIncident>,
    store: StereoToolStore,
    engine: StereoToolEngine,
    status_changed: Event<StereoToolStatusDto>,
    /// Une relecture a la fois : la derniere commencee est la derniere appliquee.
    reload_gate: tokio::sync::Mutex<()>,
    applied: Mutex<Applied>,
    last_status_key: Mutex<String>,
    runtime: Handle,
    stop: CancellationToken,
}

/// Ce que la derniere relecture a applique.
#[derive(Default)]
struct Applied {
    web_port: i32,
    binary_path: Option<String>,
    hint_key: Option<String>,
    output_gain_db: f64,
}

impl StereoToolService {
    pub fn new(
        station_id: i32,
        station_code: &str,
        db: &RadioDb,
        router: Arc<SignalRouter>,
        options: StereoToolServiceOptions,
        raise_incident: Option<RaiseIncident>,
    ) -> Self {
        let inner = Arc::new(Inner {
            station_id,
            station_code: station_code.to_owned(),
            settings: ServerSettingsStore::new(db),
            raise_incident,
            store: StereoToolStore::new(&options.state_root, station_code),
            engine: StereoToolEngine::new(router, options.engine.clone()),
            options,
            status_changed: Event::new(),
            reload_gate: tokio::sync::Mutex::new(()),
            applied: Mutex::default(),
            last_status_key: Mutex::default(),
            runtime: Handle::current(),
            stop: CancellationToken::new(),
        });
        // Sans lien fort : le superviseur appartient au service.
        let on = |weak: &Weak<Inner>, act: &dyn Fn(&Arc<Inner>)| {
            if let Some(inner) = weak.upgrade() {
                act(&inner);
            }
        };
        let weak = Arc::downgrade(&inner);
        inner
            .engine
            .on_incident(move |incident| on(&weak, &|inner| inner.on_incident(incident)));
        let weak = Arc::downgrade(&inner);
        inner
            .engine
            .on_state_changed(move |_| on(&weak, &|inner| inner.publish_if_changed()));
        let weak = Arc::downgrade(&inner);
        inner
            .engine
            .on_latency_measured(move |measured| on(&weak, &|inner| inner.on_latency_measured(measured)));
        StereoToolService {
            inner,
            poller: Mutex::new(None),
        }
    }

    pub fn store(&self) -> &StereoToolStore {
        &self.inner.store
    }

    pub fn engine(&self) -> &StereoToolEngine {
        &self.inner.engine
    }

    pub fn station_id(&self) -> i32 {
        self.inner.station_id
    }

    pub fn station_code(&self) -> &str {
        &self.inner.station_code
    }

    /// Etat change (etat, detail, preset, licence) : pousse au WebSocket.
    pub fn on_status_changed(&self, handler: impl Fn(&StereoToolStatusDto) + Send + Sync + 'static) {
        self.inner.status_changed.subscribe(handler);
    }

    /// Niveau des sorties « traité » (dB, 0 a -24), brut de remplacement compris, relu avec les autres reglages.
    pub fn output_gain_db(&self) -> f64 {
        lock(&self.inner.applied).output_gain_db
    }

    /// Port local de l'interface web de Stereo Tool quand elle tourne (mandataire de l'API) ; `None` sinon.
    pub fn ui_port(&self) -> Option<i32> {
        let port = lock(&self.inner.applied).web_port;
        (port > 0 && self.inner.engine.status().running).then_some(port)
    }

    pub async fn start(&self) {
        let inner = &self.inner;
        if let Err(error) = inner.store.ensure_directories() {
            let directory = inner.store.station_directory().display();
            tracing::warn!("Stereo Tool : dossier {directory} inaccessible ({error})");
        }
        if let Err(error) = inner.reload().await {
            tracing::warn!("Stereo Tool : reglages illisibles pour l'instant ({error}) ; traitement desactive en attendant");
        }
        inner.engine.start();
        let mut poller = lock(&self.poller);
        if poller.is_some() {
            return;
        }
        let inner = Arc::clone(inner);
        *poller = Some(tokio::spawn(
            async move {
                let polling = async {
                    loop {
                        tokio::time::sleep(inner.options.poll_every).await;
                        if let Err(error) = inner.reload().await {
                            tracing::debug!("Stereo Tool : reglages non relus ({error})");
                        }
                        inner.write_status_file(&inner.status());
                        inner.publish_if_changed();
                    }
                };
                inner.stop.run_until_cancelled(polling).await;
            }
            .in_current_span(),
        ));
    }

    /// Relit reglages, preset et licence, et donne au superviseur le lancement voulu (meme signature = rien ne bouge).
    pub async fn reload(&self) -> std::result::Result<(), DbError> {
        self.inner.reload().await
    }

    pub fn status(&self) -> StereoToolStatusDto {
        self.inner.status()
    }

    /// Morceau de la ligne d'etat du journal (« traitement TRAITÉ (latence calibrée 52 ms) ») ; vide quand le traitement integre est desactive.
    pub fn status_line(&self) -> String {
        let e = self.inner.engine.status();
        let mut extra = String::new();
        match e.state {
            ProcessingState::Off => return extra,
            ProcessingState::Processed => {
                if let Some(latency) = e.latency_ms {
                    let how = if e.latency_calibrated { "calibrée" } else { "non calibrée" };
                    extra = format!(" (latence {how} {latency:.0} ms)");
                }
                let gain = self.output_gain_db();
                if gain < 0.0 {
                    extra += &format!(", niveau {} dB", fixed(gain, 1));
                }
            }
            ProcessingState::Failsafe => {
                if let Some(error) = &e.last_error {
                    extra = format!(" ({error})");
                }
            }
            _ => {}
        }
        format!("traitement {}{extra}", StereoToolEngine::label(e.state))
    }

    // ------------------------------------------------------------------ commandes (API, auditees par l'appelant)

    /// Bypass persiste (survit au redemarrage) et applique tout de suite.
    pub async fn set_bypass(&self, bypass: bool) -> std::result::Result<(), DbError> {
        let inner = &self.inner;
        stereo_tool_settings::set_bypass(&inner.settings, &inner.station_code, bypass).await?;
        inner.engine.set_bypass(bypass);
        inner.publish_if_changed();
        Ok(())
    }

    /// Niveau des sorties « traité » (reduction en dB), persiste et applique tout de suite en rampe ; rend la valeur gardee.
    pub async fn set_output_gain(&self, db: f64) -> std::result::Result<f64, DbError> {
        let inner = &self.inner;
        let kept = stereo_tool_settings::set_output_gain(&inner.settings, &inner.station_code, db).await?;
        inner.engine.router().set_processed_gain_db(kept);
        lock(&inner.applied).output_gain_db = kept;
        inner.write_status_file(&inner.status());
        Ok(kept)
    }

    /// RADIO_STEREOTOOL_CMD est pose : le traitement integre est actif quel que soit le reglage en base.
    pub fn forced_by_environment(&self) -> bool {
        self.inner.options.env_command().is_some()
    }

    /// Active ou desactive le traitement integre (reglage en base, administration web) et l'applique tout de suite.
    pub async fn set_enabled(&self, enabled: bool) -> Result<()> {
        let inner = &self.inner;
        if enabled {
            stereo_tool_settings::enable(&inner.settings, &inner.store, &inner.station_code, Default::default()).await?;
        } else {
            stereo_tool_settings::disable(&inner.settings, &inner.station_code).await?;
        }
        self.apply().await
    }

    async fn apply(&self) -> Result<()> {
        self.inner.reload().await?;
        self.inner.publish_if_changed();
        Ok(())
    }

    pub async fn upload_sts(
        &self,
        content: impl AsyncRead + Unpin,
        file_name: &str,
        length: Option<i64>,
        user: Option<&str>,
    ) -> Result<StereoToolStsUploadResultDto> {
        let (sts, check) = self.inner.store.save_sts(content, file_name, user, length).await?;
        self.apply().await?;
        let message = if self.inner.engine.desired().is_some() {
            format!(
                "Preset « {} » enregistré : Stereo Tool redémarre avec lui (son brut aligné pendant quelques secondes).",
                sts.name
            )
        } else {
            format!(
                "Preset « {} » enregistré : il sera chargé à l'activation du traitement intégré.",
                sts.name
            )
        };
        Ok(StereoToolStsUploadResultDto {
            sts,
            warnings: check.warnings,
            message,
        })
    }

    pub async fn activate_sts(&self, file_name: &str) -> Result<StereoToolStsDto> {
        let sts = self.inner.store.activate(file_name)?;
        self.apply().await?;
        Ok(sts)
    }

    pub async fn set_licence(&self, key: &str) -> Result<()> {
        self.inner.store.set_licence(key)?;
        self.apply().await
    }

    pub async fn clear_licence(&self) -> Result<bool> {
        let removed = self.inner.store.clear_licence()?;
        self.apply().await?;
        Ok(removed)
    }

    /// Arrete la relecture, le superviseur et Stereo Tool ; attend leur fin.
    pub async fn dispose(&self) {
        self.inner.stop.cancel();
        let poller = lock(&self.poller).take();
        if let Some(poller) = poller {
            // Une panique de la relecture n'empeche pas l'arret du superviseur.
            _ = poller.await;
        }
        let inner = Arc::clone(&self.inner);
        // Bloquant : l'arret du processus peut prendre quelques secondes.
        _ = spawn_blocking(move || inner.engine.dispose()).await;
    }
}

impl Drop for StereoToolService {
    fn drop(&mut self) {
        self.inner.stop.cancel();
    }
}

impl Inner {
    async fn reload(&self) -> std::result::Result<(), DbError> {
        let _gate = self.reload_gate.lock().await;
        let code = &self.station_code;
        let keys = [
            ServerSettingsStore::stereo_tool_enabled_key(code),
            ServerSettingsStore::stereo_tool_command_key(code),
            ServerSettingsStore::stereo_tool_web_port_key(code),
            ServerSettingsStore::stereo_tool_low_latency_key(code),
            ServerSettingsStore::stereo_tool_delay_key(code),
            ServerSettingsStore::stereo_tool_bypass_key(code),
            ServerSettingsStore::stereo_tool_latency_key(code),
            ServerSettingsStore::stereo_tool_output_gain_key(code),
        ];
        let values = self.settings.get_many(&keys).await?;
        let [enabled, command, web_port, low_latency, delay_ms, bypass, latency, gain] =
            keys.map(|key| values.get(&key).map(String::as_str));
        let int = |value: Option<&str>, fallback| value.and_then(parse_int).unwrap_or(fallback);
        let o = &self.options;
        let enabled = o.env_command().is_some() || is_on(enabled);
        let command = o.env_command().or(command.filter(|c| !c.is_empty())).unwrap_or(&o.default_command);
        let web_port = int(web_port, o.default_web_port);
        let low_latency = int(low_latency, o.default_low_latency);
        let gain = stereo_tool_settings::parse_output_gain_db(gain);
        let sts = self.store.active();
        let sts_sha256 = sts.as_ref().map(|s| s.sha256.clone());
        // La latence calibree ne vaut que pour ce preset ET ce -l (la faible latence change le retard de Stereo Tool).
        let hint_key = hint_key(sts_sha256.as_deref(), low_latency);
        self.engine.set_latency_hint_frames(parse_hint(latency, &hint_key));
        self.engine.set_output_delay_ms(int(delay_ms, o.default_delay_ms));
        self.engine.set_bypass(is_on(bypass));
        self.engine.router().set_processed_gain_db(gain);
        *lock(&self.applied) = Applied {
            web_port: if enabled { web_port } else { 0 },
            binary_path: enabled.then(|| command.to_owned()),
            hint_key: Some(hint_key),
            output_gain_db: gain,
        };
        self.engine.configure(enabled.then(|| StereoToolLaunch {
            low_latency_samples: low_latency,
            sample_rate: self.engine.router().format().sample_rate,
            nice_target: o.nice_target,
            home_directory: Some(full_text_path(&self.store.home_directory())),
            sts_sha256,
            ..StereoToolLaunch::new(
                command,
                sts.map(|s| full_text_path(&self.store.sts_directory().join(s.file_name))),
                self.store.read_licence(),
                web_port,
            )
        }));
        Ok(())
    }

    fn on_latency_measured(&self, measured: &StereoToolLatencyMeasured) {
        let key = lock(&self.applied).hint_key.clone().unwrap_or_else(|| "aucun".to_owned());
        let value = format!("{key}:{}", measured.latency_frames);
        let (settings, code) = (self.settings.clone(), self.station_code.clone());
        self.runtime.spawn(
            async move {
                if let Err(error) = settings.set(&ServerSettingsStore::stereo_tool_latency_key(&code), &value).await {
                    tracing::debug!("Latence de Stereo Tool non enregistree : {error}");
                }
            }
            .in_current_span(),
        );
    }

    fn on_incident(&self, incident: &StereoToolIncident) {
        if let Some(raise) = &self.raise_incident {
            raise(IncidentDto {
                at_utc: DateTime::utc_now(),
                kind: "traitement".to_owned(),
                message: incident.message.clone(),
                entry_id: None,
                source: "server".to_owned(),
            });
        }
        self.publish_if_changed();
    }

    // ------------------------------------------------------------------ etat

    fn status(&self) -> StereoToolStatusDto {
        let e = self.engine.status();
        let sts = self.store.active();
        let LicenceInfo {
            registered,
            suffix,
            updated_utc,
        } = self.store.licence_info();
        let applied = lock(&self.applied);
        let web_port = Some(applied.web_port).filter(|port| *port > 0);
        StereoToolStatusDto {
            enabled: e.configured,
            state: e.state,
            state_label: StereoToolEngine::label(e.state).to_owned(),
            detail: e.detail,
            bypass_requested: e.bypass_requested,
            process_running: e.running,
            binary_found: e.binary_found,
            binary_path: applied.binary_path.clone(),
            web_port,
            ui_available: e.running && web_port.is_some(),
            latency_ms: e.latency_ms.map(|ms| (ms * 10.0).round_ties_even() / 10.0),
            output_delay_ms: e.output_delay_ms.round_ties_even(),
            margin_ms: e.margin_ms.map(f64::round_ties_even),
            restarts: e.restarts,
            state_since_utc: Some(e.state_since_utc),
            last_error: e.last_error,
            active_sts: sts,
            licence_registered: registered,
            licence_text: StereoToolStore::licence_text(registered, suffix.as_deref()),
            licence_suffix: suffix,
            licence_updated_utc: updated_utc,
        }
    }

    fn publish_if_changed(&self) {
        let status = self.status();
        let key = format!(
            "{}|{}|{}|{:?}|{}|{:?}|{}|{}",
            status.state,
            status.detail,
            status.bypass_requested,
            status.active_sts.as_ref().map(|s| &s.file_name),
            status.licence_registered,
            status.licence_suffix,
            status.process_running,
            status.enabled
        );
        // Le superviseur, la relecture et l'API publient en meme temps : un seul d'entre eux annonce un meme changement.
        if std::mem::replace(&mut *lock(&self.last_status_key), key.clone()) == key {
            return;
        }
        self.write_status_file(&status);
        self.status_changed.raise(&status);
    }

    fn write_status_file(&self, status: &StereoToolStatusDto) {
        let file = files::StatusFile {
            written_at_utc: DateTime::utc_now(),
            station: self.station_code.clone(),
            status: status.clone(),
        };
        // Etat informatif : sans lui, la ligne de commande garde le precedent.
        if let Ok(json) = json::FILE.to_string(&file) {
            self.store.write_status(&json);
        }
    }
}

fn is_on(value: Option<&str>) -> bool {
    value.is_some_and(|v| eq_ignore_case(v, "on") || eq_ignore_case(v, "true") || v == "1")
}

/// Cle de la derniere latence calibree : empreinte du preset et -l (« sha256/l0 »).
pub(crate) fn hint_key(sha256: Option<&str>, low_latency: i32) -> String {
    format!("{}/l{}", sha256.unwrap_or("aucun"), low_latency.max(0))
}

/// « sha256/l0:trames » : la latence n'est reprise que pour le meme preset et le meme -l.
pub(crate) fn parse_hint(value: Option<&str>, key: &str) -> Option<i32> {
    let (preset, frames) = value?.rsplit_once(':')?;
    let same = !preset.is_empty() && eq_ignore_case(preset, key);
    parse_int(frames).filter(|frames| same && *frames >= 0)
}

#[cfg(test)]
mod tests {
    use super::{hint_key, parse_hint};

    /// Lignes de `Encoder_signal_source_round_trips_and_defaults_to_processed`.
    #[test]
    fn a_calibrated_latency_is_only_reused_for_the_same_preset_and_low_latency() {
        assert_eq!(parse_hint(Some("abc:2400"), "abc"), Some(2400));
        assert_eq!(parse_hint(Some("abc:2400"), "def"), None, "latence d'un autre preset");
        // Complement ADR-0041 du 2026-10-03 : la derniere latence calibree vaut pour un preset ET un -l (la faible latence change le retard).
        let key = hint_key(Some("abc"), 0);
        assert_eq!(key, "abc/l0");
        assert_eq!(parse_hint(Some("abc/l0:2400"), &key), Some(2400));
        assert_eq!(parse_hint(Some("abc/l0:2400"), &hint_key(Some("abc"), 2048)), None, "autre -l");
        assert_eq!(
            parse_hint(Some("abc:2400"), &key),
            None,
            "valeur d'avant le complement (sans -l) : ignoree"
        );
    }
}
