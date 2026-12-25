//! `stereotool` : traitement Stereo Tool integre (ADR-0041). Reglages en base, fichiers sous RADIO_STEREOTOOL_DIR ; le serveur en marche les relit en 2 s.

use std::path::Path;

use radio_contracts::text::{fixed, is_blank};
use radio_contracts::{DateTime, StereoToolStsDto};
use radio_server_core::encoders::StereoToolStore;
use radio_server_core::encoders::stereo_tool_settings::{self, MIN_OUTPUT_GAIN_DB, StereoToolValues, parse_output_gain_db};
use radio_server_data::{ServerSettingsStore, Station};
use serde_json::Value;

use super::format::{machine, read_file, user_name};
use super::{Cli, UNKNOWN, unknown};
use crate::error::{HostError, Result};
use crate::options::parse_double;

const DEFAULT_COMMAND: &str = "/opt/stereotool/stereo_tool_cmd";
const DEFAULT_PORT: i32 = 8091;
const DEFAULT_DELAY_MS: i32 = 2000;
/// Au-dela, le serveur qui ecrit son etat toutes les 2 s est sans doute arrete.
const STALE_SECONDS: f64 = 10.0;

struct StereoTool<'a> {
    cli: &'a Cli<'a>,
    settings: ServerSettingsStore,
    store: StereoToolStore,
    station: Station,
}

pub async fn run(cli: &Cli<'_>, command: &str, station: &str, args: &[&str]) -> Result<u8> {
    let station = cli.station(station).await?;
    let settings = ServerSettingsStore::new(cli.db()?);
    let store = StereoToolStore::new(&cli.settings.stereo_tool_root, &station.code);
    let tool = StereoTool {
        cli,
        settings,
        store,
        station,
    };
    let code = tool.station.code.as_str();
    match (command, args) {
        ("status", _) => tool.status().await?,
        ("enable", _) => tool.enable().await?,
        ("disable", _) => {
            stereo_tool_settings::disable(&tool.settings, code).await?;
            let forced = if tool.forced().is_some() {
                " — attention : RADIO_STEREOTOOL_CMD l'active quand meme"
            } else {
                ""
            };
            tracing::info!("Traitement Stereo Tool integre DESACTIVE pour {code} (les sorties prennent le bus, au niveau regle){forced}");
        }
        ("bypass", ["on", ..]) => {
            stereo_tool_settings::set_bypass(&tool.settings, code, true).await?;
            tracing::info!("Bypass ACTIVE pour {code} : son brut aligne a l'antenne sous 2 s, Stereo Tool continue de tourner");
        }
        ("bypass", ["off", ..]) => {
            stereo_tool_settings::set_bypass(&tool.settings, code, false).await?;
            tracing::info!("Bypass RETIRE pour {code} : retour au traite sous 2 s");
        }
        ("reduce", [reduction, ..]) => return tool.reduce(reduction).await,
        ("sts", args) => return tool.preset(args.first().copied()).await,
        ("licence", _) => tool.licence()?,
        _ => return Ok(unknown()),
    }
    Ok(0)
}

impl StereoTool<'_> {
    /// Le binaire impose par RADIO_STEREOTOOL_CMD.
    fn forced(&self) -> Option<&str> {
        self.cli
            .settings
            .config
            .get("STEREOTOOL_CMD")
            .filter(|command| !is_blank(Some(command)))
    }

    async fn status(&self) -> Result<()> {
        let code = &self.station.code;
        let keys = [
            ServerSettingsStore::stereo_tool_enabled_key(code),
            ServerSettingsStore::stereo_tool_command_key(code),
            ServerSettingsStore::stereo_tool_web_port_key(code),
            ServerSettingsStore::stereo_tool_delay_key(code),
            ServerSettingsStore::stereo_tool_low_latency_key(code),
            ServerSettingsStore::stereo_tool_bypass_key(code),
            ServerSettingsStore::stereo_tool_output_gain_key(code),
        ];
        let values = self.settings.get_many(&keys).await?;
        let [enabled, command, port, delay, low_latency, bypass, gain] = keys.each_ref().map(|key| values.get(key).map(String::as_str));
        let forced = self.forced();
        let on = forced.is_some() || matches!(enabled, Some("on" | "true" | "1"));
        let by_environment = if forced.is_some() { " (RADIO_STEREOTOOL_CMD)" } else { "" };
        say!("Traitement integre : {}{by_environment}", if on { "ACTIVE" } else { "desactive" });
        say!("Binaire           : {}", forced.or(command).unwrap_or(DEFAULT_COMMAND));
        let port = port.map_or_else(|| DEFAULT_PORT.to_string(), str::to_owned);
        say!("Interface web     : port {port} (boucle locale + pare-feu ; ouverte par le poste via l'API)");
        say!(
            "Retard de sortie  : {} ms",
            delay.map_or_else(|| DEFAULT_DELAY_MS.to_string(), str::to_owned)
        );
        match low_latency.unwrap_or("0") {
            "0" => say!("Faible latence    : non (-l non passe, recommande)"),
            value => {
                say!(
                    "Faible latence    : -l {value} (deconseille : Stereo Tool peut ajouter du silence quand son entree arrive en retard)"
                );
            }
        }
        say!(
            "Bypass demande    : {}",
            if bypass == Some("on") { "OUI (son brut)" } else { "non" }
        );
        let gain_db = parse_output_gain_db(gain);
        if gain_db < 0.0 {
            let reduction = fixed(-gain_db, 1);
            say!("Reduction         : {reduction} dB sur les sorties traite, brut de remplacement compris (sorties brut inchangees)");
        } else {
            say!("Reduction         : aucune");
        }
        match self.store.active() {
            None => say!("Preset actif      : aucun (reglages par defaut de Stereo Tool)"),
            Some(sts) => {
                let by = sts.uploaded_by.as_ref().map(|by| format!(" par {by}")).unwrap_or_default();
                say!(
                    "Preset actif      : {} ({} octets, depose le {}{by})",
                    sts.name,
                    sts.size_bytes,
                    uploaded(&sts)
                );
            }
        }
        say!("Licence           : {}", self.licence_text());
        match std::fs::read_to_string(self.store.status_path()) {
            Ok(json) => print_state(&json)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                say!("Etat (serveur)    : aucun etat ecrit (serveur jamais lance avec cette version ?)");
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    /// Memes cles et memes bornes que l'administration web (ADR-0044).
    async fn enable(&self) -> Result<()> {
        let (options, code) = (self.cli.options, &self.station.code);
        let given = |key: &str, fallback| options.has(key).then(|| options.int(key, fallback));
        let values = StereoToolValues {
            command: options.get("cmd"),
            web_port: given("port", DEFAULT_PORT),
            delay_ms: given("delay", DEFAULT_DELAY_MS),
            low_latency: given("low-latency", 0),
        };
        stereo_tool_settings::enable(&self.settings, &self.store, code, values).await?;
        tracing::info!(
            "Traitement Stereo Tool integre ACTIVE pour {code} : le serveur en marche demarre Stereo Tool sous 2 s (sorties « traité » d'abord en brut, le temps de calibrer sa latence)"
        );
        tracing::info!(
            "Rappel : l'interface web de Stereo Tool ecoute sur toutes les interfaces sans mot de passe : ne laisser son port joignable que par le serveur (pare-feu, NetworkPolicy du chart Helm)"
        );
        Ok(())
    }

    /// Reduction positive (« 6 » = -6 dB).
    async fn reduce(&self, text: &str) -> Result<u8> {
        let Some(reduction) = parse_double(&text.replace(',', ".")).filter(|db| db.is_finite()) else {
            tracing::warn!("Reduction illisible : {text} (dB, de 0 a {})", -MIN_OUTPUT_GAIN_DB);
            return Ok(UNKNOWN);
        };
        let code = &self.station.code;
        let kept = -stereo_tool_settings::set_output_gain(&self.settings, code, -reduction.abs()).await?;
        tracing::info!(
            "Sorties « traité » de {code} reduites de {kept} dB, brut de remplacement compris (sorties « brut » inchangees) : applique en fondu par le serveur en marche sous 2 s"
        );
        Ok(0)
    }

    /// Reglages `.sts` : depot, `--list`, `--restore`, `--export`.
    async fn preset(&self, file: Option<&str>) -> Result<u8> {
        let options = self.cli.options;
        if options.has("list") {
            for sts in self.store.history() {
                let active = if sts.is_active { "*" } else { " " };
                let by = sts.uploaded_by.as_ref().map(|by| format!("  {by}")).unwrap_or_default();
                say!(
                    "{active} {:<48} {}  {} octets  {}{by}",
                    sts.file_name,
                    sts.name,
                    sts.size_bytes,
                    uploaded(&sts)
                );
            }
            return Ok(0);
        }
        if let Some(name) = options.get("restore") {
            let sts = self.store.activate(name)?;
            tracing::info!(
                "Preset {} reactive : le serveur en marche relance Stereo Tool sans couture sous 2 s",
                sts.name
            );
            return Ok(0);
        }
        if let Some(target) = options.get("export") {
            let active = self
                .store
                .active_file_path()
                .ok_or_else(|| HostError::argument("Aucun preset actif a exporter."))?;
            std::fs::copy(active, target)?;
            tracing::info!("Preset actif copie vers {target}");
            return Ok(0);
        }
        let Some(file) = file else { return Ok(unknown()) };
        if !Path::new(file).is_file() {
            return Err(HostError::argument(format!("Fichier introuvable : {file}")));
        }
        let content = read_file(file)?;
        let length = i64::try_from(content.len()).ok();
        let (sts, check) = self
            .store
            .save_sts(&content[..], &super::library::file_name(file), Some(&user_name()), length)
            .await?;
        for warning in &check.warnings {
            tracing::warn!("Preset : {warning}");
        }
        let (name, size, sha) = (&sts.name, sts.size_bytes, sts.sha256.get(..12).unwrap_or(&sts.sha256));
        tracing::info!(
            "Preset {name} enregistre et actif ({size} octets, sha256 {sha}) : le serveur en marche relance Stereo Tool sans couture sous 2 s"
        );
        Ok(0)
    }

    fn licence(&self) -> Result<()> {
        if self.cli.options.has("clear") {
            match self.store.clear_licence()? {
                true => tracing::info!("Licence retiree (Stereo Tool ajoutera son annonce au prochain demarrage, sous 2 s)"),
                false => tracing::info!("Aucune licence enregistree"),
            }
            return Ok(());
        }
        let key = crate::secret::read("Collez la cle Stereo Tool (« <…> ») puis Entree : ")?;
        self.store.set_licence(&key)?;
        tracing::info!(
            "{} : le serveur en marche relance Stereo Tool sans couture sous 2 s",
            self.licence_text()
        );
        Ok(())
    }

    fn licence_text(&self) -> String {
        let licence = self.store.licence_info();
        StereoToolStore::licence_text(licence.registered, licence.suffix.as_deref())
    }
}

fn uploaded(sts: &StereoToolStsDto) -> String {
    machine(sts.uploaded_at_utc, "%d/%m/%Y %H:%M")
}

/// Etat ecrit par le serveur en marche toutes les 2 s : TRAITÉ, BYPASS, SECOURS BRUT, DÉMARRAGE.
fn print_state(json: &str) -> Result<()> {
    let unreadable = || HostError::invalid("Etat du traitement illisible");
    let root: Value = serde_json::from_str(json).map_err(|_| unreadable())?;
    let status = &root["status"];
    let written = root["writtenAtUtc"].as_str().and_then(DateTime::parse).ok_or_else(unreadable)?;
    let age = (DateTime::utc_now().to_utc() - written.to_utc()).as_seconds_f64();
    let text = |key: &str| status[key].as_str().unwrap_or_default();
    say!("Etat (serveur)    : {} — {}", text("stateLabel"), text("detail"));
    let stopped = if age > STALE_SECONDS { " (serveur arrete ?)" } else { "" };
    let latency = status["latencyMs"]
        .as_f64()
        .map_or_else(|| "—".to_owned(), |ms| format!("{} ms", fixed(ms, 0)));
    let restarts = status["restarts"].as_i64().unwrap_or_default();
    say!(
        "                    ecrit il y a {} s{stopped} ; latence {latency}, relances {restarts}",
        fixed(age, 0)
    );
    Ok(())
}
