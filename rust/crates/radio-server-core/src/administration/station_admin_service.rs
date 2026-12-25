//! Porte de `Administration/StationAdminService.cs`.

use std::collections::HashMap;
use std::sync::LazyLock;

use radio_contracts::text::eq_ignore_case;
use radio_contracts::{DateTime, LockHolderKind, TimeZone, text};
use radio_server_data::{
    ActionListRow, AdCampaign, AdCampaignSlot, AirLock, AsRunEntry, CartwallLayoutRow, Category, CategoryRule, Clock, ClockSlot,
    ClockSlotBranch, DbError, EncoderProfileRow, Entity, EventRow, GridAssignment, GridException, IncidentRow, LogEntryRow, LogHourRow,
    LogList, MediaItem, MediaItemCategory, MusicTemplate, MusicTemplateSlot, NowPlayingSettingsRow, PlaylistEntryRow, RadioDb,
    RadioDbContext, RotationRules, ScanRoot, ScanRun, ServerSettingRow, Station, SyncVersionRow, TriggerBindingRow, UserPermissionRow,
    VirtualFolder, VirtualFolderItem, params, transaction,
};
use regex::Regex;

use super::{lock_station_clocks, lock_station_templates, station_changes};
use crate::error::{CoreError, Result};
use crate::support::{count32, like};

/// Une station vue de l'administration : identite, fuseau d'antenne, etat, taille de la mediatheque.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StationInfo {
    pub id: i32,
    pub code: String,
    pub name: String,
    pub time_zone: String,
    pub is_enabled: bool,
    pub created_at_utc: DateTime,
    pub media_count: i32,
}

/// Modification partielle (API, contrat 1.15) : un champ absent reste tel quel.
#[derive(Debug, Clone, Default)]
pub struct StationPatch<'p> {
    pub name: Option<&'p str>,
    pub time_zone: Option<&'p str>,
    pub is_enabled: Option<bool>,
}

/// Fuseaux proposes par l'administration web (saisie libre acceptee : tout identifiant IANA connu).
pub const SUGGESTED_TIME_ZONES: [&str; 23] = [
    "Europe/Paris",
    "Europe/Brussels",
    "Europe/Luxembourg",
    "Europe/Zurich",
    "Europe/Monaco",
    "Europe/London",
    "Europe/Madrid",
    "Europe/Rome",
    "Europe/Berlin",
    "America/Montreal",
    "America/Toronto",
    "America/Martinique",
    "America/Guadeloupe",
    "America/Cayenne",
    "Indian/Reunion",
    "Indian/Mayotte",
    "Pacific/Noumea",
    "Pacific/Tahiti",
    "Africa/Abidjan",
    "Africa/Dakar",
    "Africa/Casablanca",
    "Africa/Tunis",
    "UTC",
];

static CODE_PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[A-Za-z0-9][A-Za-z0-9_-]{0,31}$").expect("motif"));

/// Stations du serveur : creation, nom, fuseau, activation. Partage par la ligne de commande (`station add`) et l'administration web (ADR-0044), pour que
/// les deux appliquent les memes regles. Le code d'une station ne change jamais une fois cree : il nomme les reglages en base
/// (« logger.retentionDays:CODE »), les dossiers (presets Stereo Tool, piges) et les stations autorisees des comptes. Erreurs : [`CoreError::Argument`]
/// (saisie invalide), [`CoreError::InvalidOperation`] (station deja presente, inconnue).
#[derive(Clone)]
pub struct StationAdminService {
    db: RadioDb,
}

impl StationAdminService {
    pub const MAX_CODE_LENGTH: usize = 32;
    pub const MAX_NAME_LENGTH: usize = 128;

    pub fn new(db: &RadioDb) -> Self {
        StationAdminService { db: db.clone() }
    }

    pub async fn list(&self) -> std::result::Result<Vec<StationInfo>, DbError> {
        let mut db = self.db.context();
        let stations = db.query::<Station>().order_by("`Code`").to_list().await?;
        let counts = db
            .rows::<(i32, i64)>(
                "SELECT `StationId`, COUNT(*) FROM `MediaItems` WHERE NOT `IsMissing` GROUP BY `StationId`",
                &params![],
            )
            .await?;
        let counts: HashMap<i32, i64> = counts.into_iter().collect();
        let count = |id| counts.get(&id).copied().unwrap_or(0);
        Ok(stations
            .into_iter()
            .map(|s| {
                let count = count(s.id);
                to_info(s, count)
            })
            .collect())
    }

    /// Station par code (casse ignoree) ; `None` si inconnue.
    pub async fn get(&self, code: &str) -> std::result::Result<Option<StationInfo>, DbError> {
        Ok(self.list().await?.into_iter().find(|s| eq_ignore_case(&s.code, code.trim())))
    }

    /// Cree une station. `time_zone` absent ou vide : [`default_time_zone`](Self::default_time_zone). `if_missing` (initialisation d'un conteneur) : une
    /// station deja presente n'est pas une erreur, elle est rendue telle quelle sans rien modifier. Rend la station, et si elle vient d'etre creee.
    pub async fn create(&self, code: &str, name: Option<&str>, time_zone: Option<&str>, if_missing: bool) -> Result<(StationInfo, bool)> {
        let code = code.trim();
        if let Some(existing) = self.get(code).await? {
            if if_missing {
                return Ok((existing, false));
            }
            return Err(CoreError::invalid(format!("La station {} existe déjà.", existing.code)));
        }
        if let Some(error) = Self::code_error(Some(code)) {
            return Err(CoreError::Argument(error));
        }
        let name = clean_name(name, code)?;
        let zone = match time_zone.map(str::trim).filter(|z| !z.is_empty()) {
            Some(zone) => zone.to_owned(),
            None => Self::default_time_zone(),
        };
        if let Some(error) = Self::time_zone_error(Some(&zone)) {
            return Err(CoreError::Argument(error));
        }
        let mut station = Station {
            code: code.to_owned(),
            name,
            time_zone: zone,
            ..Default::default()
        };
        self.db.context().add(&mut station).await?;
        station_changes::raise(&station.code);
        Ok((to_info(station, 0), true))
    }

    /// Nom, fuseau et activation d'une station existante (le code ne change pas).
    pub async fn update(&self, code: &str, name: Option<&str>, time_zone: &str, is_enabled: bool) -> Result<StationInfo> {
        let zone = time_zone.trim();
        if let Some(error) = Self::time_zone_error(Some(zone)) {
            return Err(CoreError::Argument(error));
        }
        let mut db = self.db.context();
        let stations = db.query::<Station>().tracked_list().await?;
        let station = stations.into_iter().find(|s| eq_ignore_case(&s.code, code.trim()));
        let mut station = station.ok_or_else(|| unknown(code))?;
        station.name = clean_name(name, &station.code)?;
        station.time_zone = zone.to_owned();
        station.is_enabled = is_enabled;
        db.update(&mut station).await?;
        station_changes::raise(&station.code);
        let present = db
            .query::<MediaItem>()
            .filter("`StationId` = ? AND NOT `IsMissing`", params![station.id]);
        let count = present.count().await?;
        Ok(to_info(station.into_inner(), count))
    }

    pub async fn patch(&self, code: &str, patch: &StationPatch<'_>) -> Result<StationInfo> {
        let current = self.get(code).await?.ok_or_else(|| unknown(code))?;
        self.update(
            &current.code,
            Some(patch.name.unwrap_or(&current.name)),
            patch.time_zone.unwrap_or(&current.time_zone),
            patch.is_enabled.unwrap_or(current.is_enabled),
        )
        .await
    }

    /// Supprime une station et toutes ses donnees en base (mediatheque indexee, programmation, log, playlist, as-run, incidents, evenements, encodeurs,
    /// reglages « …:CODE », versions de synchronisation), dans une transaction. Les fichiers sur le disque (audio, piges, voice tracks, presets Stereo
    /// Tool) ne sont jamais effaces : seule la base les oublie. L'audit garde ses lignes (historique). Refusee tant que le verrou d'antenne de la station
    /// est tenu (serveur ou studio) : l'antenne doit etre arretee d'abord (le gestionnaire multi-stations l'arrete lui-meme avant d'appeler cette
    /// methode, ADR-0049).
    pub async fn delete(&self, code: &str) -> Result<StationInfo> {
        let info = self.get(code).await?.ok_or_else(|| unknown(code))?;
        let mut db = self.db.context();
        let lock = db.query::<AirLock>().filter("`StationId` = ?", params![info.id]).first().await?;
        if let Some(lock) = lock
            && lock.holder_kind != LockHolderKind::None.value()
            && lock.lease_until_utc.is_some_and(|until| until > DateTime::utc_now())
        {
            return Err(CoreError::invalid(format!(
                "L'antenne de {} est tenue par « {} » : arrêtez-la (désactivez la station, ou arrêtez le serveur ou le studio qui la tient) avant de la supprimer.",
                info.code,
                lock.holder_name.unwrap_or_default()
            )));
        }
        transaction!(db, {
            delete_all(&mut db, &info).await?;
            Ok::<_, DbError>(())
        })?;
        station_changes::raise(&info.code);
        Ok(info)
    }

    /// Message d'erreur pour un code de station invalide, `None` s'il convient (lettres, chiffres, « - » et « _ », 32 caracteres au plus).
    pub fn code_error(code: Option<&str>) -> Option<String> {
        let Some(code) = code.filter(|c| !c.trim().is_empty()) else {
            return Some("Code de station obligatoire.".to_owned());
        };
        if text::len(code) > Self::MAX_CODE_LENGTH {
            return Some(format!("Code de station : {} caractères au plus.", Self::MAX_CODE_LENGTH));
        }
        (!CODE_PATTERN.is_match(code))
            .then(|| "Code de station : lettres, chiffres, « - » et « _ » seulement, sans espace (ex. DEMO).".to_owned())
    }

    /// Message d'erreur pour un fuseau inconnu, `None` s'il est reconnu (identifiant IANA, ex. Europe/Paris).
    pub fn time_zone_error(time_zone: Option<&str>) -> Option<String> {
        let given = time_zone.unwrap_or_default();
        given
            .trim()
            .parse::<TimeZone>()
            .is_err()
            .then(|| format!("Fuseau horaire inconnu : {given} (identifiant IANA attendu, ex. Europe/Paris)"))
    }

    /// Fuseau d'une nouvelle station sans fuseau donne : TZ s'il designe un fuseau connu (conteneur), sinon Europe/Paris.
    pub fn default_time_zone() -> String {
        let zone = std::env::var("TZ").unwrap_or_default();
        let zone = zone.trim().trim_start_matches(':');
        let known = zone.parse::<TimeZone>().is_ok();
        if known { zone.to_owned() } else { "Europe/Paris".to_owned() }
    }
}

fn unknown(code: &str) -> CoreError {
    CoreError::invalid(format!("Station inconnue : {code}"))
}

fn clean_name(name: Option<&str>, code: &str) -> Result<String> {
    let name = name.map(str::trim).filter(|n| !n.is_empty()).unwrap_or(code);
    if text::len(name) > StationAdminService::MAX_NAME_LENGTH {
        return Err(CoreError::argument(format!(
            "Nom de station : {} caractères au plus.",
            StationAdminService::MAX_NAME_LENGTH
        )));
    }
    Ok(name.to_owned())
}

fn to_info(s: Station, media_count: i64) -> StationInfo {
    StationInfo {
        id: s.id,
        code: s.code,
        name: s.name,
        time_zone: s.time_zone,
        is_enabled: s.is_enabled,
        created_at_utc: s.created_at,
        media_count: count32(media_count),
    }
}

async fn delete_all(db: &mut RadioDbContext, station: &StationInfo) -> std::result::Result<(), DbError> {
    const CLOCKS: &str = "SELECT `Id` FROM `Clocks` WHERE `StationId` = ?";
    const TEMPLATES: &str = "SELECT `Id` FROM `MusicTemplates` WHERE `StationId` = ?";
    const CAMPAIGNS: &str = "SELECT `Id` FROM `AdCampaigns` WHERE `StationId` = ?";
    const CATEGORIES: &str = "SELECT `Id` FROM `Categories` WHERE `StationId` = ?";
    const FOLDERS: &str = "SELECT `Id` FROM `VirtualFolders` WHERE `StationId` = ?";
    const MEDIA: &str = "SELECT `Id` FROM `MediaItems` WHERE `StationId` = ?";

    let id = station.id;
    // MariaDB : sequences puis horloges de la station, d'abord, dans l'ordre d'un enregistrement d'horloge (sequences citees, ligne de l'horloge, puis
    // creneaux) ; la suppression efface ensuite creneaux et horloges sans croiser un enregistrement en cours.
    lock_station_templates(db, id).await?;
    lock_station_clocks(db, id).await?;
    // Regles des comptes sur cette station (ADR-0059) : une station recreee plus tard sous le meme code ne rendrait rien a personne.
    db.query::<UserPermissionRow>()
        .filter("`Station` = ?", params![&station.code])
        .delete()
        .await?;
    // Enfants d'abord : la suppression ne compte sur aucune cascade de la base (cles auto-referencees en Restrict, SQLite sans cles etrangeres).
    owned::<LogEntryRow>(db, id).await?;
    owned::<LogHourRow>(db, id).await?;
    owned::<PlaylistEntryRow>(db, id).await?;
    owned::<AsRunEntry>(db, id).await?;
    owned::<IncidentRow>(db, id).await?;
    owned::<CartwallLayoutRow>(db, id).await?;
    owned::<AirLock>(db, id).await?;
    owned::<ScanRun>(db, id).await?;
    owned::<GridAssignment>(db, id).await?;
    owned::<GridException>(db, id).await?;
    // Cas des creneaux Condition (contrat 1.30) avant leurs creneaux.
    let slots = format!("`ClockSlotId` IN (SELECT `Id` FROM `ClockSlots` WHERE `ClockId` IN ({CLOCKS}))");
    db.query::<ClockSlotBranch>().filter(slots, params![id]).delete().await?;
    children::<ClockSlot>(db, "ClockId", CLOCKS, id).await?;
    owned::<Clock>(db, id).await?;
    children::<MusicTemplateSlot>(db, "MusicTemplateId", TEMPLATES, id).await?;
    owned::<MusicTemplate>(db, id).await?;
    children::<AdCampaignSlot>(db, "AdCampaignId", CAMPAIGNS, id).await?;
    owned::<AdCampaign>(db, id).await?;
    owned::<LogList>(db, id).await?;
    owned::<RotationRules>(db, id).await?;
    children::<CategoryRule>(db, "CategoryId", CATEGORIES, id).await?;
    owned::<EventRow>(db, id).await?;
    owned::<TriggerBindingRow>(db, id).await?;
    owned::<ActionListRow>(db, id).await?;
    owned::<EncoderProfileRow>(db, id).await?;
    owned::<NowPlayingSettingsRow>(db, id).await?;
    children::<VirtualFolderItem>(db, "VirtualFolderId", FOLDERS, id).await?;
    children::<VirtualFolderItem>(db, "MediaItemId", MEDIA, id).await?;
    children::<MediaItemCategory>(db, "CategoryId", CATEGORIES, id).await?; // categories secondaires
    children::<MediaItemCategory>(db, "MediaItemId", MEDIA, id).await?;
    db.query::<VirtualFolder>()
        .filter("`StationId` = ?", params![id])
        .update("`ParentId` = NULL", params![])
        .await?;
    owned::<VirtualFolder>(db, id).await?;
    owned::<MediaItem>(db, id).await?;
    db.query::<Category>()
        .filter("`StationId` = ?", params![id])
        .update("`ParentId` = NULL", params![])
        .await?;
    owned::<Category>(db, id).await?;
    owned::<ScanRoot>(db, id).await?;
    owned::<SyncVersionRow>(db, id).await?;
    let suffix = format!("%:{}", like::escape(&station.code));
    db.query::<ServerSettingRow>()
        .filter(
            format!("`Key` LIKE ? {} OR `Key` = ?", like::ESCAPE),
            params![suffix, format!("scheduling.generationLock:{id}")],
        )
        .delete()
        .await?;
    db.query::<Station>().filter("`Id` = ?", params![id]).delete().await?;
    Ok(())
}

/// Les lignes d'une table qui porte la station.
async fn owned<T: Entity>(db: &mut RadioDbContext, station_id: i32) -> std::result::Result<u64, DbError> {
    db.query::<T>().filter("`StationId` = ?", params![station_id]).delete().await
}

/// Les lignes filles de `parents`, une selection qui attend le numero de la station.
async fn children<T: Entity>(db: &mut RadioDbContext, column: &str, parents: &str, station_id: i32) -> std::result::Result<u64, DbError> {
    let filter = format!("`{column}` IN ({parents})");
    db.query::<T>().filter(filter, params![station_id]).delete().await
}
