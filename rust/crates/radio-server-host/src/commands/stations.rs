//! `station`, `category`, `root`.

use radio_contracts::ItemKind;
use radio_contracts::text::{eq_ignore_case, parse_int};
use radio_server_core::administration::{MediaAdminService, StationAdminService};
use radio_server_core::health::AirFillSettings;
use radio_server_core::scheduling::auto_generation_service::AutoGenerateSettings;
use radio_server_data::{Category, MediaItem, ServerSettingsStore, Station, params};

use super::Cli;
use crate::error::{HostError, Result};

pub async fn list(cli: &Cli<'_>) -> Result<u8> {
    let mut db = cli.db()?.context();
    for s in db.query::<Station>().order_by("`Code`").to_list().await? {
        let count = db
            .query::<MediaItem>()
            .filter("`StationId` = ? AND NOT `IsMissing`", params![s.id])
            .count()
            .await?;
        say!("{:>3}  {:<12} {:<32} {:<16} {count} titres", s.id, s.code, s.name, s.time_zone);
    }
    Ok(0)
}

/// `--if-missing` (initialisation d'un conteneur) : succes sans rien modifier si la station existe.
pub async fn add(cli: &Cli<'_>, code: &str, name: &str) -> Result<u8> {
    let service = StationAdminService::new(cli.db()?);
    let created = service
        .create(code, Some(name), cli.options.get("tz"), cli.options.has("if-missing"))
        .await;
    let (station, created) = match created.map_err(HostError::from) {
        Err(error) if error.is_invalid_operation() => {
            tracing::warn!("{error}");
            return Ok(1);
        }
        result => result?,
    };
    match created {
        true => tracing::info!("Station {} creee (id {}, fuseau {})", station.code, station.id, station.time_zone),
        false => tracing::info!("Station {} deja presente : rien a creer", station.code),
    }
    Ok(0)
}

pub async fn add_category(cli: &Cli<'_>, station: &str, code: &str, name: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let service = MediaAdminService::new(cli.db()?);
    let category = service
        .create_category(station.id, code, Some(name), kind(cli), cli.options.get("color"))
        .await?;
    tracing::info!("Categorie {} ({}) creee", category.code, category.kind);
    Ok(0)
}

pub async fn add_root(cli: &Cli<'_>, station: &str, path: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let service = MediaAdminService::new(cli.db()?);
    let root = service
        .add_root(
            station.id,
            path,
            !cli.options.has("no-recursive"),
            kind(cli),
            cli.options.get("category"),
            None,
        )
        .await?;
    tracing::info!("Racine {} ajoutee (id {})", root.path, root.id);
    Ok(0)
}

fn kind(cli: &Cli<'_>) -> ItemKind {
    cli.options.get("kind").and_then(ItemKind::parse).unwrap_or(ItemKind::Music)
}

/// Bouche-trous, secours et generation automatique : reglages relus a chaque demande par le serveur a l'antenne, donc pris en compte sans redemarrage.
pub async fn show(cli: &Cli<'_>, code: &str) -> Result<u8> {
    let station = cli.station(code).await?;
    print(cli, &station).await
}

async fn print(cli: &Cli<'_>, station: &Station) -> Result<u8> {
    let db = cli.db()?;
    say!(
        "Station {} : bouche-trous et secours (reglages lus a chaque demande, sans redemarrage)",
        station.code
    );
    for line in AirFillSettings::describe(db, station, None).await? {
        say!("  {line}");
    }
    let auto = AutoGenerateSettings::read(&ServerSettingsStore::new(db), &station.code).await?;
    say!(
        "Station {} : generation automatique de la programmation (lue a chaque tour par run, sans redemarrage)",
        station.code
    );
    say!(
        "  {}  [{}, .time, .days, .alertDays]",
        auto.describe(),
        ServerSettingsStore::auto_generate_enabled_key(&station.code)
    );
    Ok(0)
}

pub async fn set(cli: &Cli<'_>, code: &str) -> Result<u8> {
    let station = cli.station(code).await?;
    let db = cli.db()?;
    let categories = db
        .context()
        .query::<Category>()
        .filter("`StationId` = ?", params![station.id])
        .to_list()
        .await?;
    let edit = Edit {
        cli,
        store: ServerSettingsStore::new(db),
        station: &station,
        categories,
    };
    let code = station.code.as_str();
    edit.categories("filler-short", &ServerSettingsStore::filler_short_key(code), false)
        .await?;
    edit.categories("filler-long", &ServerSettingsStore::filler_long_key(code), false)
        .await?;
    edit.categories("emergency-category", &ServerSettingsStore::emergency_category_key(code), true)
        .await?;

    let max = AutoGenerateSettings::MAX_DAYS;
    let days = |text: &str, min: i32| {
        parse_int(text)
            .filter(|days| (min..=max).contains(days))
            .map(|days| days.to_string())
    };
    let switch = |text: &str| AutoGenerateSettings::parse_switch(text).map(|on| if on { "on" } else { "off" }.to_owned());
    let time = |text: &str| AutoGenerateSettings::parse_time(text).map(|time| time.format("%H:%M").to_string());
    edit.value(
        "auto-generate",
        &ServerSettingsStore::auto_generate_enabled_key(code),
        switch,
        "on ou off",
    )
    .await?;
    edit.value(
        "auto-generate-at",
        &ServerSettingsStore::auto_generate_time_key(code),
        time,
        "heure locale HH:mm",
    )
    .await?;
    edit.value(
        "auto-generate-days",
        &ServerSettingsStore::auto_generate_days_key(code),
        |v| days(v, 1),
        &format!("1 a {max} jours"),
    )
    .await?;
    edit.value(
        "auto-generate-alert",
        &ServerSettingsStore::auto_generate_alert_days_key(code),
        |v| days(v, 0),
        &format!("0 a {max} jours"),
    )
    .await?;
    print(cli, &station).await
}

struct Edit<'a> {
    cli: &'a Cli<'a>,
    store: ServerSettingsStore,
    station: &'a Station,
    categories: Vec<Category>,
}

impl Edit<'_> {
    /// Une liste de codes de categories ; « default » (ou « - ») rend la valeur par defaut.
    async fn categories(&self, option: &str, key: &str, single: bool) -> Result<()> {
        let Some(value) = self.cli.options.get(option) else { return Ok(()) };
        if ["", "-", "default", "defaut", "none", "aucune", "aucun", "heure", "hour"].contains(&value.trim().to_lowercase().as_str()) {
            return self.reset(key).await;
        }
        let codes = AirFillSettings::parse_codes(Some(value));
        let codes = codes.iter().map(|code| self.category_code(code)).collect::<Result<Vec<_>>>()?;
        if single && codes.len() != 1 {
            return Err(HostError::argument(format!("--{option} attend un seul code de categorie")));
        }
        self.store(key, &codes.join(",")).await
    }

    async fn value(&self, option: &str, key: &str, read: impl Fn(&str) -> Option<String>, expected: &str) -> Result<()> {
        let Some(value) = self.cli.options.get(option) else { return Ok(()) };
        if ["default", "defaut", "-"].contains(&value.trim().to_lowercase().as_str()) {
            return self.reset(key).await;
        }
        let read = read(value).ok_or_else(|| HostError::argument(format!("--{option} : valeur illisible « {value} » ({expected})")))?;
        self.store(key, &read).await
    }

    async fn reset(&self, key: &str) -> Result<()> {
        self.store.remove(key).await?;
        tracing::info!("{key} : valeur par defaut");
        Ok(())
    }

    async fn store(&self, key: &str, value: &str) -> Result<()> {
        self.store.set(key, value).await?;
        tracing::info!("{key} = {value}");
        Ok(())
    }

    /// Le code tel qu'il est ecrit en base.
    fn category_code(&self, code: &str) -> Result<String> {
        let exact = self.categories.iter().find(|c| c.code == code);
        if let Some(found) = exact.or_else(|| self.categories.iter().find(|c| eq_ignore_case(&c.code, code))) {
            return Ok(found.code.clone());
        }
        let mut known: Vec<&str> = self.categories.iter().map(|c| c.code.as_str()).collect();
        known.sort_by_key(|code| code.to_uppercase());
        let more = if known.len() > 30 { ", ..." } else { "" };
        known.truncate(30);
        let (station, known) = (&self.station.code, known.join(", "));
        Err(HostError::argument(format!(
            "Categorie inconnue pour {station} : {code} (codes connus : {known}{more})"
        )))
    }
}
