//! Porte de `Migration/MairListModel.cs` : photographie des tables mAirList (schema v24) utiles a la migration (ADR-0032). Les noms suivent la base
//! source ; les dates y sont en heure locale.

use std::collections::BTreeMap;
use std::fmt;
use std::pin::Pin;
use std::time::Duration;

use futures_util::{Stream, stream};
use radio_contracts::DateTime;
use radio_contracts::text::len;
use radio_server_encoders::BoxFuture;

use super::MairListMapping;
use crate::error::Result;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlFolder {
    pub idx: i64,
    pub parent: Option<i64>,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlStorage {
    pub idx: i64,
    pub name: String,
    pub default_location: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MlItem {
    pub idx: i64,
    pub title: String,
    pub artist: String,
    pub kind: String,
    pub duration: Option<f64>,
    pub total_duration: Option<f64>,
    pub amplification: Option<f64>,
    pub comment: Option<String>,
    pub storage: Option<i64>,
    pub filename: Option<String>,
    pub xml_data: Option<String>,
    pub created: Option<DateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlItemFolder {
    pub item: i64,
    pub folder: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MlCue {
    pub item: i64,
    pub kind: String,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlAttribute {
    pub item: i64,
    pub name: String,
    pub value: String,
}

/// Restriction : 168 caracteres, lundi 0 h en premier (une par heure de la semaine), plus une periode de validite.
#[derive(Debug, Clone, PartialEq)]
pub struct MlRestriction {
    pub item: i64,
    pub hours: String,
    pub not_before: Option<DateTime>,
    pub not_after: Option<DateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlConfig {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlFolderConfig {
    pub folder: i64,
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlSubplaylist {
    pub idx: i64,
    pub name: String,
    pub target_duration_sec: i32,
}

/// Modele d'heure (templates) ou modele musical (musictemplates) : le XML porte la structure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlTemplate {
    pub idx: i64,
    pub name: String,
    pub xml: String,
}

/// Affectation jour × heure ; `weekday` 1 = lundi … 7 = dimanche (ISO) ; `subplaylist` 0 = liste principale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlAssignment {
    pub subplaylist: i64,
    pub condition: String,
    pub weekday: i32,
    pub hour: i32,
    pub template: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MlCampaign {
    pub item: i64,
    pub campaign: i64,
    pub description: Option<String>,
    pub priority: i32,
    pub not_before: Option<DateTime>,
    pub not_after: Option<DateTime>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlCampaignEntry {
    pub item: i64,
    pub campaign: i64,
    pub weekday: i32,
    pub hour: i32,
    pub block: i32,
}

/// Ligne d'as-run (playlistlog) ; debut en heure locale de la station.
#[derive(Debug, Clone, PartialEq)]
pub struct MlPlayLog {
    pub start_local: DateTime,
    pub studio: Option<String>,
    pub item: Option<i64>,
    pub unique_id: Option<String>,
    pub duration: Option<f64>,
    pub listeners_start: Option<i64>,
    pub listeners_stop: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct MairListSnapshot {
    pub folders: Vec<MlFolder>,
    pub storages: Vec<MlStorage>,
    pub items: Vec<MlItem>,
    pub item_folders: Vec<MlItemFolder>,
    pub cues: Vec<MlCue>,
    pub attributes: Vec<MlAttribute>,
    pub restrictions: Vec<MlRestriction>,
    pub config: Vec<MlConfig>,
    pub folder_config: Vec<MlFolderConfig>,
    pub subplaylists: Vec<MlSubplaylist>,
    pub templates: Vec<MlTemplate>,
    pub music_templates: Vec<MlTemplate>,
    pub template_assignments: Vec<MlAssignment>,
    pub music_template_assignments: Vec<MlAssignment>,
    pub campaigns: Vec<MlCampaign>,
    pub campaign_entries: Vec<MlCampaignEntry>,
}

/// Des lignes d'as-run, au fil de leur lecture.
pub type PlayLogStream<'a> = Pin<Box<dyn Stream<Item = Result<MlPlayLog>> + Send + 'a>>;

/// Source des donnees mAirList (`IMairListSource`) : la base MySQL, ou une photographie en memoire pour les tests.
pub trait MairListSource: Send + Sync {
    fn load(&self) -> BoxFuture<'_, Result<MairListSnapshot>>;
    /// As-run dans l'ordre, en flux (des millions de lignes sur une base de plusieurs annees), a partir d'une date locale optionnelle.
    fn play_log(&self, from_local: Option<DateTime>) -> PlayLogStream<'_>;
}

pub struct InMemoryMairListSource {
    snapshot: MairListSnapshot,
    log: Vec<MlPlayLog>,
}

impl InMemoryMairListSource {
    pub fn new(snapshot: MairListSnapshot, mut log: Vec<MlPlayLog>) -> Self {
        log.sort_by_key(|l| l.start_local);
        InMemoryMairListSource { snapshot, log }
    }
}

impl MairListSource for InMemoryMairListSource {
    fn load(&self) -> BoxFuture<'_, Result<MairListSnapshot>> {
        Box::pin(async { Ok(self.snapshot.clone()) })
    }

    fn play_log(&self, from_local: Option<DateTime>) -> PlayLogStream<'_> {
        let kept = self.log.iter().filter(move |l| from_local.is_none_or(|from| l.start_local >= from));
        Box::pin(stream::iter(kept.cloned().map(Ok)))
    }
}

pub struct MairListImportOptions {
    pub station_id: i32,
    /// Racine locale des medias (ex. /srv/audio) : remplace le prefixe des stockages mAirList.
    pub media_root: String,
    /// Prefixe commun des stockages mAirList (defaultLocation), ex. D:\mairlist ; `None` = dossier commun a tous les stockages, deduit de la base.
    pub source_prefix: Option<String>,
    pub dry_run: bool,
    pub import_as_run: bool,
    pub as_run_from_local: Option<DateTime>,
    /// Verifier la presence des fichiers sous `media_root` (IsMissing) ; faux = tout est repute present, le scan corrigera.
    pub check_files: bool,
    /// Correspondance des dossiers, stockages, dossiers de rotation et listes d'ecran (`None` = regles par nom integrees).
    pub mapping: Option<MairListMapping>,
}

impl MairListImportOptions {
    pub fn new(station_id: i32, media_root: impl Into<String>) -> Self {
        MairListImportOptions {
            station_id,
            media_root: media_root.into(),
            source_prefix: None,
            dry_run: false,
            import_as_run: true,
            as_run_from_local: None,
            check_files: true,
            mapping: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MairListImportReport {
    pub counts: BTreeMap<String, i32>,
    pub warnings: Vec<String>,
    pub elapsed: Duration,
    pub dry_run: bool,
    /// Correspondance appliquee (familles des dossiers et stockages, rotation, listes d'ecran), une ligne par decision.
    pub mapping: Vec<String>,
}

impl MairListImportReport {
    pub fn add(&mut self, counter: &str, n: i32) {
        *self.counts.entry(counter.to_owned()).or_default() += n;
    }

    pub fn warn(&mut self, message: impl Into<String>) {
        if self.warnings.len() < 5000 {
            self.warnings.push(message.into());
        }
        self.add("avertissements", 1);
    }
}

impl fmt::Display for MairListImportReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let action = if self.dry_run { "SIMULATION" } else { "IMPORT" };
        writeln!(f, "{action} mAirList en {:.1} s", self.elapsed.as_secs_f64())?;
        for (i, (counter, n)) in self.counts.iter().enumerate() {
            let line_end = if i == 0 { "" } else { "\n" };
            write!(f, "{line_end}  {} {n:>8}", padded(counter, 28))?;
        }
        Ok(())
    }
}

/// `{texte,-largeur}` : complete par des espaces.
pub(super) fn padded(text: &str, width: usize) -> String {
    format!("{text}{}", " ".repeat(width.saturating_sub(len(text))))
}
