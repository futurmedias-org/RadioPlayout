//! Generation des heures de log : contexte du generateur, ecriture par liste, apercu, simulation.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Days, TimeDelta};
use radio_contracts::{
    ConflictSeverity, DateTime, DateTimeKind, GenerationListReportDto, GenerationPreviewDto, GenerationPreviewHourDto, GenerationReportDto,
    GenerationStep, ItemKind, LogHourDto, LogListDto, ScheduleConflictDto, ScheduleConflictKind, TimeZone, schedule_conflict_text,
    tracked_generation,
};
use radio_server_data::{
    AdCampaign, AsRunEntry, Category, CategoryRule, Clock, ClockSlot, DbError, GridAssignment, GridException, LogEntryRow, LogHourRow,
    LogList, MediaItem, MediaItemCategory, MusicTemplate, MusicTemplateSlot, PlaylistEntryRow, RadioDbContext, Station, SyncBatch,
    VirtualFolder, list, params, transaction, voice_slot_columns,
};

use super::SchedulingService;
use super::screens::{MAIN, ScreenHours, apply_integration, load_screen_hours, load_screens, station_rules};
use crate::error::CoreError;
use crate::grid_time::{find_time_zone, floor_hour};
use crate::scheduling::catalog::{Candidate, MediaCatalog};
use crate::scheduling::dotnet::DotnetRandom;
use crate::scheduling::error::{Result, SchedulingError};
use crate::scheduling::gap_fill_planner::RotationSnapshot;
use crate::scheduling::generation_lock;
use crate::scheduling::grid_resolver::{GridResolver, hour_starts};
use crate::scheduling::log_generator::{CampaignBooking, GenerationContext, HOUR_MS, HourPlan, HourRequest, LogGenerator};
use crate::scheduling::scheduling_mapping as mapping;
use crate::scheduling::screen_reservation::ScreenPlan;
use crate::scheduling::separation_index::SeparationIndex;
use crate::support::compute;

/// Attente du verrou de generation, sauf demande contraire.
const LOCK_WAIT: Duration = Duration::from_secs(15);

/// Colonnes d'un element que la programmation ne lit pas. Les marqueurs etendus en font partie : une ligne de log n'en garde aucun.
const UNUSED_MEDIA_COLUMNS: &[&str] = &[
    "ContentHash",
    "Label",
    "Publisher",
    "Author",
    "Composer",
    "Isrc",
    "Language",
    "MusicalKey",
    "Comment",
    "Codec",
    "WaveformPeaks",
    "Intro2Ms",
    "Intro3Ms",
    "HookInMs",
    "HookFadeMs",
    "HookOutMs",
    "LoopInMs",
    "LoopOutMs",
    "AnchorMs",
    "AutoHookInMs",
    "AutoHookOutMs",
];

/// Recoit l'avancement d'une generation suivie (contrat 1.27) : appele sur la tache de la generation, a chaque etape et apres chaque heure tiree ; ne doit pas
/// bloquer longtemps.
pub type GenerationProgress = Arc<dyn Fn(GenerationStepReport) + Send + Sync>;

#[derive(Clone)]
pub struct GenerationOptions {
    /// Regenerer les heures deja planifiees (jamais celles deja chargees dans la playlist). Faux : seulement les heures manquantes, et les heures principales
    /// vides jamais retouchees quand la grille leur donne une horloge ou un modele.
    pub overwrite: bool,
    /// Graine du tirage (tests, reproduction d'un rapport). `None` = aleatoire.
    pub seed: Option<i32>,
    /// Liste de log a generer (0 = principale).
    pub log_list_id: i32,
    /// Ne pas ecraser les heures modifiees a la main (elles sont comptees comme ignorees, avec une note).
    pub keep_manual: bool,
    /// Audit (ADR-0031) : qui demande la generation et depuis quel poste (`None` = « génération »).
    pub requested_by: Option<String>,
    pub requested_from: Option<String>,
    /// Toutes les listes de la station (complement ADR-0020 du 2026-09-30) : les ecrans d'abord, puis la liste principale, qui reserve leur place ;
    /// `log_list_id` est alors ignore.
    pub all_lists: bool,
    /// Attente maximale du verrou de generation (une seule generation a la fois par station) ; `None` = 15 s.
    pub lock_wait: Option<Duration>,
    pub progress: Option<GenerationProgress>,
    /// Plage d'heures locales de la station appliquee a chaque jour (fin incluse, contrat 1.27) ; `None` = toute la journee.
    pub local_hours: Option<(i32, i32)>,
}

impl Default for GenerationOptions {
    fn default() -> Self {
        GenerationOptions {
            overwrite: true,
            seed: None,
            log_list_id: LogListDto::MAIN_ID,
            keep_manual: false,
            requested_by: None,
            requested_from: None,
            all_lists: false,
            lock_wait: None,
            progress: None,
            local_hours: None,
        }
    }
}

impl fmt::Debug for GenerationOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GenerationOptions")
            .field("overwrite", &self.overwrite)
            .field("seed", &self.seed)
            .field("log_list_id", &self.log_list_id)
            .field("all_lists", &self.all_lists)
            .field("keep_manual", &self.keep_manual)
            .field("local_hours", &self.local_hours)
            .finish_non_exhaustive()
    }
}

/// Avancement d'une generation (complement ADR-0011 du 2026-11-09) : etape, heures parcourues (tirees ou laissees telles quelles) sur heures a parcourir (heures de
/// la periode × listes), liste en cours (index a partir de 1), derniere heure tiree. Une liste ecrite (transaction validee) l'est pour de bon : `lists_written` en
/// donne le nombre, dans l'ordre de la generation.
#[derive(Debug, Clone, PartialEq)]
pub struct GenerationStepReport {
    pub step: GenerationStep,
    pub hours_done: usize,
    pub hours_total: usize,
    pub list_name: Option<String>,
    pub list_index: usize,
    pub list_count: usize,
    pub hour_utc: Option<DateTime>,
    pub lists_written: usize,
}

/// Heure simulee ([`SchedulingService::simulate`]) : horloge et sequence resolues, lignes (dont musique), duree d'antenne des lignes, duree planifiee et ecart a
/// l'heure, conflits du generateur.
#[derive(Debug, Clone, PartialEq)]
pub struct SimulatedHour {
    pub hour_start_utc: DateTime,
    pub clock: Option<String>,
    pub sequence: Option<String>,
    pub entries: usize,
    pub music_entries: usize,
    pub air_ms: i64,
    pub planned_ms: i32,
    pub delta_ms: i32,
    pub conflicts: Vec<ScheduleConflictDto>,
}

/// Horloge et sequence que la grille donne a une heure (noms). `stamp` : empreinte de l'horloge et de la sequence (identifiants de leurs creneaux, recrees a chaque
/// enregistrement) : une horloge modifiee entre l'apercu et la confirmation change le jeton de l'apercu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HourSources {
    pub clock: Option<String>,
    pub sequence: Option<String>,
    pub stamp: String,
}

/// Qui tient le verrou de generation, tel que le refus le dira : « admin (10.1.2.3) », « génération automatique », « génération ».
pub fn holder(options: &GenerationOptions) -> String {
    match (&options.requested_by, &options.requested_from) {
        (None, _) => "génération".to_owned(),
        (Some(by), None) => by.clone(),
        (Some(by), Some(from)) => format!("{by} ({from})"),
    }
}

/// Ce que le generateur et l'editeur lisent d'une station pour une periode et une liste.
pub(super) struct Context {
    pub generation: GenerationContext,
    pub clocks: HashMap<i32, Arc<Clock>>,
    pub grid: GridResolver,
    /// Duree cible de la liste generee (ecran pub) ; l'heure entiere pour la liste principale.
    pub target_ms: i32,
    /// Dernier element passe ou prevu avant la periode.
    pub previous: Option<Arc<Candidate>>,
}

/// Periode et liste d'un [`Context`].
#[derive(Clone, Copy, Default)]
pub(super) struct Scope<'a> {
    pub station_id: i32,
    pub from_utc: DateTime,
    pub to_utc: DateTime,
    /// Heures qui vont etre regenerees : leurs lignes ne comptent pas dans l'historique.
    pub replaced_hours: &'a [DateTime],
    pub log_list_id: i32,
    /// Lignes de playlist en attente qui vont etre remplacees (« Régénérer la suite ») : hors de l'historique.
    pub replaced_playlist_ids: &'a [i64],
}

impl Context {
    pub fn time_zone(&self) -> TimeZone {
        self.generation.time_zone
    }

    /// Horloge et sequence que la grille donne a une heure.
    pub fn sources(&self, hour: DateTime) -> (Option<Arc<Clock>>, Option<Arc<MusicTemplate>>) {
        let cell = self.grid.resolve(hour).cell;
        let clock = cell.clock_id.and_then(|id| self.clocks.get(&id)).cloned();
        (
            clock,
            cell.music_template_id.and_then(|id| self.generation.templates.get(&id)).cloned(),
        )
    }

    pub async fn load(db: &mut RadioDbContext, scope: Scope<'_>) -> Result<Self> {
        let Scope {
            station_id,
            from_utc,
            to_utc,
            replaced_hours,
            log_list_id,
            replaced_playlist_ids,
        } = scope;
        let of_station = || params![station_id];
        let station = db.query::<Station>().filter("`Id` = ?", of_station()).first().await?;
        let station = station.ok_or_else(|| unknown_station(station_id))?;
        let rules = station_rules(db, station_id).await?;
        let categories = db.query::<Category>().filter("`StationId` = ?", of_station()).to_list().await?;
        let category_rules = db
            .query::<CategoryRule>()
            .filter("`CategoryId` IN ?", params![list(categories.iter().map(|c| c.id))])
            .to_list()
            .await?;
        let category_rules: HashMap<i32, CategoryRule> = category_rules.into_iter().map(|r| (r.category_id, r)).collect();
        let folders = db
            .query::<VirtualFolder>()
            .filter("`StationId` = ?", of_station())
            .to_list()
            .await?;
        let templates = db
            .query::<MusicTemplate>()
            .filter("`StationId` = ?", of_station())
            .include()
            .to_list()
            .await?;
        let clocks = db
            .query::<Clock>()
            .filter("`StationId` = ?", of_station())
            .include()
            .to_list()
            .await?;
        let tz = find_time_zone(Some(&station.time_zone));
        let grid = grid_resolver(db, station_id, log_list_id, tz).await?;

        // Ecran pub : duree cible de la liste et reservations des campagnes actives sur la periode.
        let target_ms = if log_list_id == MAIN {
            None
        } else {
            let row = db
                .query::<LogList>()
                .filter("`Id` = ? AND `StationId` = ?", params![log_list_id, station_id]);
            row.column::<Option<i32>>("`TargetMs`").await?.flatten()
        };
        let from_date = from_utc.in_zone(tz).date() - Days::new(1);
        let to_date = to_utc.in_zone(tz).date() + Days::new(1);
        let campaigns = db
            .query::<AdCampaign>()
            .filter(
                "`StationId` = ? AND `IsActive` AND `EndDate` >= ? AND `StartDate` <= ?",
                params![station_id, from_date, to_date],
            )
            .include()
            .to_list()
            .await?;
        let bookings = campaigns.iter().flat_map(|c| {
            c.slots.iter().filter(|s| s.log_list_id == log_list_id).map(|s| CampaignBooking {
                campaign_id: c.id,
                name: c.name.clone(),
                media_item_id: c.media_item_id,
                priority: c.priority,
                start_date: c.start_date,
                end_date: c.end_date,
                day_of_week: s.day_of_week,
                hour: s.hour,
                log_list_id: s.log_list_id,
                count: s.count,
            })
        });
        let campaigns = bookings.collect();

        // Catalogue : sans la forme d'onde ni les textes inutiles (50 000 lignes restent legeres).
        let membership = groups(
            db.rows(
                "SELECT `i`.`MediaItemId`, `i`.`VirtualFolderId` FROM `VirtualFolderItems` AS `i` \
                 JOIN `VirtualFolders` AS `f` ON `i`.`VirtualFolderId` = `f`.`Id` WHERE `f`.`StationId` = ?",
                &of_station(),
            )
            .await?,
        );
        // Categories secondaires : une requete, comme les dossiers ; un titre sans ligne garde une liste vide (meme tirage qu'avant).
        let mut secondary = groups(
            db.query::<MediaItemCategory>()
                .filter(
                    "`CategoryId` IN (SELECT `Id` FROM `Categories` WHERE `StationId` = ?)",
                    of_station(),
                )
                .columns("`MediaItemId`, `CategoryId`")
                .await?,
        );
        secondary.values_mut().for_each(|ids| ids.sort_unstable());
        let mut membership = membership;
        let items = db
            .query::<MediaItem>()
            .filter(
                "`StationId` = ? AND NOT `IsMissing` AND `IsEnabled` AND `DuplicateOfId` IS NULL",
                of_station(),
            )
            .to_list_without(UNUSED_MEDIA_COLUMNS)
            .await?;
        let ids = |map: &mut HashMap<i64, Vec<i32>>, id: i64| map.remove(&id).unwrap_or_default();
        let candidates: Vec<Arc<Candidate>> = items
            .iter()
            .map(|m| Arc::new(Candidate::from_media(m, ids(&mut membership, m.id), ids(&mut secondary, m.id))))
            .collect();
        let mut catalog = MediaCatalog::new(candidates).with_categories(&categories).with_folders(&folders);

        // Historique : as-run, log planifie (hors heures regenerees, et hors copies de cet ecran dans les heures principales : elles vont etre remplacees),
        // playlist en attente, dans la fenetre de separation.
        let separations = [rules.title_separation_min, rules.artist_separation_min, rules.album_separation_min]
            .into_iter()
            .chain(
                category_rules
                    .values()
                    .flat_map(|r| [r.title_separation_min.unwrap_or(0), r.artist_separation_min.unwrap_or(0)]),
            );
        let window = TimeDelta::minutes(separations.max().unwrap_or(0).max(60).into());
        let (lo, hi) = (from_utc - window, to_utc + window);
        let mut passages: Vec<(i64, DateTime)> = db
            .query::<AsRunEntry>()
            .filter(
                "`StationId` = ? AND `MediaItemId` IS NOT NULL AND `StartedAtUtc` >= ? AND `StartedAtUtc` < ?",
                params![station_id, lo, hi],
            )
            .columns("`MediaItemId`, `StartedAtUtc`")
            .await?;
        // COALESCE : une ligne sans ecran n'est pas une copie (NULL = ? rendrait toute la condition inconnue).
        let planned: Vec<(i64, DateTime)> = db
            .rows(
                "SELECT `e`.`MediaItemId`, `e`.`ScheduledAtUtc` FROM `LogEntries` AS `e` JOIN `LogHours` AS `h` ON `e`.`LogHourId` = `h`.`Id` \
                 WHERE `e`.`StationId` = ? AND `e`.`MediaItemId` IS NOT NULL AND `e`.`ScheduledAtUtc` >= ? AND `e`.`ScheduledAtUtc` < ? \
                 AND NOT ((`h`.`LogListId` = ? OR COALESCE(`e`.`ScreenListId`, -1) = ?) AND `h`.`HourStartUtc` IN ?)",
                &params![station_id, lo, hi, log_list_id, log_list_id, list(replaced_hours.iter().copied())],
            )
            .await?;
        let pending: Vec<(i64, DateTime)> = db
            .query::<PlaylistEntryRow>()
            .filter("`StationId` = ? AND `MediaItemId` IS NOT NULL AND `Status` < 3", of_station())
            .filter_if(
                !replaced_playlist_ids.is_empty(),
                "NOT (`Id` IN ?)",
                params![list(replaced_playlist_ids.iter().copied())],
            )
            .columns("`MediaItemId`, COALESCE(`ScheduledAtUtc`, `UpdatedAtUtc`)")
            .await?;
        passages.extend(planned);
        passages.extend(pending);
        let mut history = SeparationIndex::new();
        let mut previous: Option<(Arc<Candidate>, DateTime)> = None;
        for (id, at) in passages {
            let Some(c) = catalog.by_id(id).cloned() else { continue };
            history.record(&c, at);
            catalog.touch(&c, at);
            if at < from_utc && previous.as_ref().is_none_or(|(_, last)| at > *last) {
                previous = Some((c, at));
            }
        }

        Ok(Context {
            generation: GenerationContext {
                campaigns,
                category_rules,
                templates: templates.into_iter().map(|t| (t.id, Arc::new(t))).collect(),
                time_zone: tz,
                ..GenerationContext::new(catalog, history, rules)
            },
            clocks: clocks.into_iter().map(|c| (c.id, Arc::new(c))).collect(),
            grid,
            target_ms: target_ms.filter(|t| *t > 0).unwrap_or(HOUR_MS),
            previous: previous.map(|(c, _)| c),
        })
    }
}

fn groups(rows: Vec<(i64, i32)>) -> HashMap<i64, Vec<i32>> {
    let mut groups: HashMap<i64, Vec<i32>> = HashMap::new();
    for (key, value) in rows {
        groups.entry(key).or_default().push(value);
    }
    groups
}

fn unknown_station(station_id: i32) -> CoreError {
    CoreError::argument(format!("Station #{station_id} inconnue"))
}

fn utc(t: DateTime) -> DateTime {
    t.with_kind(DateTimeKind::Utc)
}

async fn grid_resolver(db: &mut RadioDbContext, station_id: i32, log_list_id: i32, tz: TimeZone) -> Result<GridResolver, DbError> {
    let of_list = "`StationId` = ? AND `LogListId` = ?";
    let grid = db
        .query::<GridAssignment>()
        .filter(of_list, params![station_id, log_list_id])
        .to_list()
        .await?;
    let exceptions = db
        .query::<GridException>()
        .filter(of_list, params![station_id, log_list_id])
        .to_list()
        .await?;
    Ok(GridResolver::new(tz, &grid, &exceptions))
}

/// Avancement d'une liste dans une generation : son nom, son rang (a partir de 1) parmi `count`, les heures parcourues avant elle, le total.
struct ListTrack<'a> {
    progress: Option<&'a GenerationProgress>,
    name: String,
    index: usize,
    count: usize,
    before: usize,
    total: usize,
}

impl ListTrack<'_> {
    fn report(&self, step: GenerationStep, done_in_list: usize, hour_utc: Option<DateTime>) {
        if let Some(progress) = self.progress {
            progress(GenerationStepReport {
                step,
                hours_done: self.before + done_in_list,
                hours_total: self.total,
                list_name: Some(self.name.clone()),
                list_index: self.index,
                list_count: self.count,
                hour_utc,
                lists_written: self.index - 1,
            });
        }
    }
}

/// Toutes les listes sont ecrites : les heures principales gardees sont recalees.
fn finishing(progress: Option<&GenerationProgress>, total: usize, list_name: Option<String>, lists: usize) {
    if let Some(progress) = progress {
        progress(GenerationStepReport {
            step: GenerationStep::Finishing,
            hours_done: total,
            hours_total: total,
            list_name,
            list_index: lists,
            list_count: lists,
            hour_utc: None,
            lists_written: lists,
        });
    }
}

/// Ce que la generation d'une liste laisse ou reprend.
#[derive(Default)]
struct Selection {
    to_generate: Vec<DateTime>,
    /// Heures vides reprises sans ecraser.
    empty: HashSet<DateTime>,
    skipped: usize,
    conflicts: Vec<ScheduleConflictDto>,
}

/// Une heure tiree, prete a ecrire.
struct Drawn {
    row: LogHourRow,
    integrated: Vec<i32>,
}

impl SchedulingService {
    /// Genere (ou regenere) les heures de [from, to[ et les persiste. Transactionnel par liste : tout ou rien. Une seule generation a la fois par station (verrou en
    /// base, [`generation_lock`]) : une generation manuelle et la generation automatique de la nuit ne se croisent jamais ([`SchedulingError::GenerationBusy`] si le
    /// verrou n'est pas libre a temps). Toutes les listes (`all_lists`) : les ecrans d'abord, puis la liste principale qui reserve leur place ; un ecran genere seul
    /// recalcule la duree des heures principales deja planifiees (sans toucher a leurs lignes).
    ///
    /// Annulation : abandonner le futur. La liste en cours n'est pas ecrite (transaction), les listes deja ecrites le restent, le verrou est rendu.
    pub async fn generate(
        &self,
        station_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
        options: &GenerationOptions,
    ) -> Result<GenerationReportDto, SchedulingError> {
        let lease = generation_lock::acquire(&self.db, station_id, &holder(options), options.lock_wait.unwrap_or(LOCK_WAIT)).await?;
        let report = self.generate_held(station_id, from_utc, to_utc, options).await;
        lease.release().await;
        report
    }

    /// Comme [`generate`](Self::generate), pour un appelant qui tient deja le verrou de generation (generation suivie, complement ADR-0011 du 2026-11-09 : le verrou
    /// est pris avant de rendre la main au poste, pour que le refus d'une seconde generation soit immediat). L'avancement va a `options.progress`.
    pub async fn generate_held(
        &self,
        station_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
        options: &GenerationOptions,
    ) -> Result<GenerationReportDto, SchedulingError> {
        // Synchronisation des postes (ADR-0048) : toute la periode, toutes les listes et le recalage des heures principales incrementent une seule fois.
        SyncBatch::run(
            &self.db,
            self.generate_lists(station_id, floor_hour(utc(from_utc)), utc(to_utc), options),
        )
        .await
    }

    async fn generate_lists(
        &self,
        station_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
        options: &GenerationOptions,
    ) -> Result<GenerationReportDto, SchedulingError> {
        // Plage d'heures de chaque jour (contrat 1.27) : les heures hors plage ne sont ni parcourues, ni generees, ni recalees.
        let (mut hours, mut outside) = (hour_starts(from_utc, to_utc).collect::<Vec<_>>(), HashSet::new());
        if options.local_hours.is_some() {
            let mut db = self.db.context();
            let tz = db
                .query::<Station>()
                .filter("`Id` = ?", params![station_id])
                .column::<String>("`TimeZone`")
                .await?;
            let tz = find_time_zone(tz.as_deref());
            outside = hours
                .iter()
                .copied()
                .filter(|h| !tracked_generation::in_window(*h, tz, options.local_hours))
                .collect();
            hours.retain(|h| !outside.contains(h));
        }
        let progress = options.progress.as_ref();
        let lists = self.lists(station_id).await?;
        if !options.all_lists {
            let one = lists.iter().find(|l| l.id == options.log_list_id);
            let track = ListTrack {
                progress,
                name: one.map_or_else(|| format!("liste {}", options.log_list_id), |l| l.name.clone()),
                index: 1,
                count: 1,
                before: 0,
                total: hours.len(),
            };
            let (report, _) = self
                .generate_list(station_id, from_utc, to_utc, &hours, options, options.log_list_id, &track)
                .await?;
            if options.log_list_id != MAIN {
                finishing(progress, hours.len(), Some(track.name), 1);
                self.retime_main_hours(station_id, from_utc, to_utc, &outside).await?;
            }
            return Ok(report);
        }
        let started = Instant::now();
        // Ordre de la generation : les ecrans d'abord, puis la liste principale qui reserve leur place.
        let (main, screens): (Vec<LogListDto>, Vec<LogListDto>) = lists.into_iter().partition(LogListDto::is_main);
        let count = screens.len() + main.len();
        let total = hours.len() * count;
        let mut parts: Vec<(LogListDto, GenerationReportDto)> = Vec::with_capacity(count);
        let mut kept = outside;
        for (i, l) in screens.into_iter().chain(main).enumerate() {
            let track = ListTrack {
                progress,
                name: l.name.clone(),
                index: i + 1,
                count,
                before: hours.len() * i,
                total,
            };
            let (report, written) = self
                .generate_list(station_id, from_utc, to_utc, &hours, options, l.id, &track)
                .await?;
            if l.is_main() {
                parts.insert(0, (l, report));
                kept.extend(written);
            } else {
                parts.push((l, report));
            }
        }
        // Heures principales conservees (modifiees a la main) : leur duree est recalculee avec les ecrans qui viennent d'etre generes.
        if parts.len() > 1 {
            finishing(progress, total, None, count);
            self.retime_main_hours(station_id, from_utc, to_utc, &kept).await?;
        }
        let sum = |of: fn(&GenerationReportDto) -> i32| parts.iter().map(|(_, r)| of(r)).sum();
        let lists = parts.iter().map(|(l, r)| GenerationListReportDto {
            log_list_id: l.id,
            code: l.code.clone(),
            name: l.name.clone(),
            hours_generated: r.hours_generated,
            hours_skipped: r.hours_skipped,
            entries: r.entries,
        });
        let conflicts = parts.iter().flat_map(|(l, r)| {
            r.conflicts.iter().map(|c| ScheduleConflictDto {
                message: if l.is_main() {
                    c.message.clone()
                } else {
                    format!("{} : {}", l.name, c.message)
                },
                ..c.clone()
            })
        });
        Ok(GenerationReportDto {
            station_id,
            from_utc,
            to_utc,
            hours_generated: sum(|r| r.hours_generated),
            hours_skipped: sum(|r| r.hours_skipped),
            entries: sum(|r| r.entries),
            conflicts: conflicts.collect(),
            elapsed_seconds: started.elapsed().as_secs_f64(),
            lists: Some(lists.collect()),
        })
    }

    /// Generation d'une liste (sans verrou : l'appelant le tient). Retourne le rapport et les heures ecrites.
    #[allow(clippy::too_many_arguments)]
    async fn generate_list(
        &self,
        station_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
        hours: &[DateTime],
        options: &GenerationOptions,
        list_id: i32,
        track: &ListTrack<'_>,
    ) -> Result<(GenerationReportDto, HashSet<DateTime>), SchedulingError> {
        let started = Instant::now();
        let mut db = self.db.context();
        let existing = db
            .query::<LogHourRow>()
            .filter(
                "`StationId` = ? AND `LogListId` = ? AND `HourStartUtc` >= ? AND `HourStartUtc` < ?",
                params![station_id, list_id, from_utc, to_utc],
            )
            .to_list()
            .await?;
        let existing: HashMap<DateTime, LogHourRow> = existing.into_iter().map(|h| (h.hour_start_utc, h)).collect();
        let Selection {
            to_generate,
            empty,
            mut skipped,
            mut conflicts,
        } = select_hours(&mut db, hours, &existing, options, list_id).await?;

        // Heures laissees telles quelles (chargees, gardees, voix) : parcourues des maintenant ; la lecture de la grille, de la mediatheque et de l'historique qui
        // suit peut prendre quelques secondes sur une grande mediatheque.
        let mut walked = hours.len() - to_generate.len();
        track.report(GenerationStep::Preparing, walked, None);
        let scope = Scope {
            station_id,
            from_utc,
            to_utc,
            replaced_hours: &to_generate,
            log_list_id: list_id,
            replaced_playlist_ids: &[],
        };
        let mut ctx = Context::load(&mut db, scope).await?;
        // Liste principale : ecrans inseres dans chaque heure par leurs evenements (heure complete, ecrans compris), et heures des ecrans (generees juste avant)
        // que les creneaux Ecran recopient.
        let (mut screens, mut screen_hours) = (ScreenPlan::default(), ScreenHours::new());
        if list_id == MAIN {
            screens = load_screens(&mut db, station_id, ctx.time_zone(), &to_generate).await?;
            screen_hours = load_screen_hours(&mut db, station_id, &to_generate, Some(&ctx.generation.catalog)).await?;
        }
        ctx.generation.rng = DotnetRandom::with_seed(options.seed);
        ctx.generation.screen_hours.clone_from(&screen_hours);
        let tz = ctx.time_zone();
        let mut engine = Engine::new(ctx);

        // Le tirage se fait en memoire, avant la transaction : une reprise de MariaDB recrit les memes lignes, sans retirer. Le generateur rend la main apres
        // chaque heure, pour qu'un arret du serveur soit vu tout de suite et non a la fin de la liste.
        let mut drawn: Vec<Drawn> = Vec::with_capacity(to_generate.len());
        let mut refilled = 0;
        for hour in to_generate {
            tokio::task::yield_now().await;
            walked += 1;
            let (clock, template) = engine.sources(hour);
            // Heure vide reprise sans horloge ni modele dans la grille : elle resterait vide, elle n'est pas touchee (ni erreur chaque nuit).
            if empty.contains(&hour) {
                if clock.is_none() && template.is_none() {
                    skipped += 1;
                    track.report(GenerationStep::Generating, walked, Some(hour));
                    continue;
                }
                refilled += 1;
            }
            let mut plan = engine.generate(hour, clock.clone(), template.clone(), list_id, &screens);
            let integrated: Vec<i32> = plan.integrated.iter().map(|i| i.list_id).collect();
            plan.conflicts.extend(screens.conflicts(hour, tz, &integrated));
            conflicts.extend_from_slice(&plan.conflicts);
            let row = self.hour_row(
                station_id,
                list_id,
                &plan,
                clock.as_deref(),
                template.as_deref(),
                options,
                existing.get(&hour),
            );
            drawn.push(Drawn { row, integrated });
            track.report(GenerationStep::Generating, walked, Some(hour));
        }
        // Une seule ecriture pour la liste (tout ou rien) : sur une longue periode, c'est l'etape la plus longue apres le tirage.
        track.report(GenerationStep::Saving, hours.len(), None);
        let replaced: Vec<LogHourRow> = drawn.iter().filter_map(|d| existing.get(&d.row.hour_start_utc).cloned()).collect();
        let ctx = &mut db;
        transaction!(ctx, {
            if list_id == MAIN {
                for d in &drawn {
                    apply_integration(ctx, station_id, d.row.hour_start_utc, &d.integrated, Some(&screen_hours)).await?;
                }
            }
            if !replaced.is_empty() {
                ctx.query::<LogEntryRow>()
                    .filter("`LogHourId` IN ?", params![list(replaced.iter().map(|h| h.id))])
                    .delete()
                    .await?;
            }
            let mut rows: Vec<LogHourRow> = drawn.iter().map(|d| d.row.clone()).collect();
            let mut save = ctx.save();
            save.remove_range(&replaced).add_range(&mut rows);
            save.commit().await?;
            Ok::<_, SchedulingError>(())
        })?;

        let entries: usize = drawn.iter().map(|d| d.row.entries.len()).sum();
        let integrated: usize = drawn.iter().map(|d| d.integrated.len()).sum();
        let count = |severity| conflicts.iter().filter(|c| c.severity == severity).count();
        let elapsed_seconds = started.elapsed().as_secs_f64();
        tracing::info!(
            "Génération station {station_id} liste {list_id} : {} heure(s), {entries} élément(s), {} erreur(s), {} avertissement(s) en {elapsed_seconds:.2} s{}{}",
            drawn.len(),
            count(ConflictSeverity::Error),
            count(ConflictSeverity::Warning),
            if integrated > 0 {
                format!(" ; {integrated} écran(s) intégré(s) dans les heures")
            } else {
                String::new()
            },
            if refilled > 0 {
                format!(" ; dont {refilled} heure(s) vide(s) regénérée(s)")
            } else {
                String::new()
            },
        );
        let report = GenerationReportDto {
            station_id,
            from_utc,
            to_utc,
            hours_generated: drawn.len() as i32,
            hours_skipped: skipped as i32,
            entries: entries as i32,
            conflicts,
            elapsed_seconds,
            lists: None,
        };
        Ok((report, drawn.iter().map(|d| d.row.hour_start_utc).collect()))
    }

    #[allow(clippy::too_many_arguments)]
    fn hour_row(
        &self,
        station_id: i32,
        list_id: i32,
        plan: &HourPlan,
        clock: Option<&Clock>,
        template: Option<&MusicTemplate>,
        options: &GenerationOptions,
        previous: Option<&LogHourRow>,
    ) -> LogHourRow {
        let now = (self.now)();
        LogHourRow {
            station_id,
            hour_start_utc: plan.hour_start_utc,
            clock_id: clock.map(|c| c.id),
            clock_name: clock.map(|c| c.name.clone()),
            generated_at_utc: now,
            log_list_id: list_id,
            music_template_id: template.map(|t| t.id),
            music_template_name: template.map(|t| t.name.clone()),
            version: previous.map_or(1, |h| h.version + 1),
            edited_by: Some(options.requested_by.clone().unwrap_or_else(|| "génération".to_owned())),
            edited_from: options.requested_from.clone(),
            edited_at_utc: Some(now),
            planned_ms: plan.planned_ms,
            delta_ms: plan.delta_ms,
            screens_ms: plan.screens_ms(),
            state: 0,
            conflicts_json: mapping::conflicts_to_json(&plan.conflicts),
            entries: plan
                .entries
                .iter()
                .zip(0..)
                .map(|(e, position)| mapping::to_row(e, station_id, 0, position))
                .collect(),
            ..LogHourRow::default()
        }
    }

    /// Regenere une heure. `lock_wait` : attente du verrou de generation ; `None` = 15 s. L'API attend moins que le delai ordinaire d'un poste (complement ADR-0011 du
    /// 2026-11-09).
    pub async fn regenerate_hour(
        &self,
        station_id: i32,
        hour_start_utc: DateTime,
        seed: Option<i32>,
        log_list_id: i32,
        lock_wait: Option<Duration>,
    ) -> Result<GenerationReportDto, SchedulingError> {
        let hour = floor_hour(hour_start_utc);
        let options = GenerationOptions {
            seed,
            log_list_id,
            lock_wait,
            ..GenerationOptions::default()
        };
        self.generate(station_id, hour, hour + TimeDelta::hours(1), &options).await
    }

    /// Horloge et sequence que la grille donne a une heure de la liste principale, sans rien generer : apercu de « Régénérer la suite ».
    pub async fn grid_for_hour(&self, station_id: i32, hour_start_utc: DateTime) -> Result<HourSources> {
        let hour = floor_hour(utc(hour_start_utc));
        let preview = self.preview(station_id, hour, hour + TimeDelta::hours(1), MAIN).await?;
        let row = preview.hours.into_iter().next().unwrap_or_default();
        let mut db = self.db.context();
        let mut clock_slots: Vec<i32> = Vec::new();
        let mut template_slots: Vec<i32> = Vec::new();
        if let Some(id) = row.clock_id {
            clock_slots = db
                .query::<ClockSlot>()
                .filter("`ClockId` = ?", params![id])
                .order_by("`Id`")
                .columns("`Id`")
                .await?;
        }
        if let Some(id) = row.music_template_id {
            template_slots = db
                .query::<MusicTemplateSlot>()
                .filter("`MusicTemplateId` = ?", params![id])
                .order_by("`Id`")
                .columns("`Id`")
                .await?;
        }
        let part = |id: Option<i32>, slots: Vec<i32>| {
            let slots: Vec<String> = slots.iter().map(i32::to_string).collect();
            format!("{}:{}", id.map(|id| id.to_string()).unwrap_or_default(), slots.join(","))
        };
        Ok(HourSources {
            stamp: format!(
                "{}|{}",
                part(row.clock_id, clock_slots),
                part(row.music_template_id, template_slots)
            ),
            clock: row.clock_name,
            sequence: row.music_template_name,
        })
    }

    /// Simulation d'une generation de la liste principale sur [from, to[ : meme moteur, memes horloges, sequences, regles et historique, mais rien n'est ecrit, aucun
    /// verrou n'est pris et les heures existantes ne sont pas regardees. Les ecrans (listes separees) ne sont pas simules.
    pub async fn simulate(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime, seed: Option<i32>) -> Result<Vec<SimulatedHour>> {
        simulate(&mut self.db.context(), station_id, from_utc, to_utc, seed).await
    }

    /// Apercu avant generation : pour chaque heure de la periode, ce qui existe (etat, edition manuelle) et l'horloge que la grille donnerait.
    pub async fn preview(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime, log_list_id: i32) -> Result<GenerationPreviewDto> {
        let (from_utc, to_utc) = (floor_hour(utc(from_utc)), utc(to_utc));
        let mut db = self.db.context();
        let of_station = || params![station_id];
        let tz = db
            .query::<Station>()
            .filter("`Id` = ?", of_station())
            .column::<String>("`TimeZone`")
            .await?;
        let tz = find_time_zone(Some(&tz.ok_or_else(|| unknown_station(station_id))?));
        let resolver = grid_resolver(&mut db, station_id, log_list_id, tz).await?;
        let clocks = db
            .query::<Clock>()
            .filter("`StationId` = ?", of_station())
            .columns::<(i32, String)>("`Id`, `Name`")
            .await?;
        let clocks: HashMap<i32, String> = clocks.into_iter().collect();
        let sequences = db
            .query::<MusicTemplate>()
            .filter("`StationId` = ?", of_station())
            .columns::<(i32, String)>("`Id`, `Name`")
            .await?;
        let sequences: HashMap<i32, String> = sequences.into_iter().collect();
        let existing = db
            .query::<LogHourRow>()
            .filter(
                "`StationId` = ? AND `LogListId` = ? AND `HourStartUtc` >= ? AND `HourStartUtc` < ?",
                params![station_id, log_list_id, from_utc, to_utc],
            )
            .columns::<(DateTime, i32, bool)>("`HourStartUtc`, `State`, `IsManuallyEdited`")
            .await?;
        let existing: HashMap<DateTime, (i32, bool)> = existing.into_iter().map(|(hour, state, edited)| (hour, (state, edited))).collect();
        let hour = |h: DateTime| {
            let resolved = resolver.resolve(h);
            let (clock_id, music_template_id) = (resolved.cell.clock_id, resolved.cell.music_template_id);
            let known = existing.get(&h);
            GenerationPreviewHourDto {
                hour_start_utc: h,
                clock_id,
                clock_name: clock_id.and_then(|id| clocks.get(&id).cloned()),
                exists: known.is_some(),
                state: known.map_or(-1, |(state, _)| *state),
                is_manually_edited: known.is_some_and(|(_, edited)| *edited),
                exception_note: resolved.exception_note,
                music_template_id,
                music_template_name: music_template_id.and_then(|id| sequences.get(&id).cloned()),
            }
        };
        Ok(GenerationPreviewDto {
            station_id,
            log_list_id,
            from_utc,
            to_utc,
            hours: hour_starts(from_utc, to_utc).map(hour).collect(),
        })
    }

    pub async fn hour(&self, station_id: i32, hour_start_utc: DateTime, log_list_id: i32) -> Result<Option<LogHourDto>> {
        let mut db = self.db.context();
        let one = "`StationId` = ? AND `LogListId` = ? AND `HourStartUtc` = ?";
        let row = db
            .query::<LogHourRow>()
            .filter(one, params![station_id, log_list_id, floor_hour(hour_start_utc)])
            .include()
            .first()
            .await?;
        Ok(row.as_ref().map(mapping::log_hour_dto))
    }

    /// Heures de [from, to[, avec leurs lignes si `include_entries`.
    pub async fn hours(
        &self,
        station_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
        include_entries: bool,
        log_list_id: i32,
    ) -> Result<Vec<LogHourDto>> {
        let mut db = self.db.context();
        let mut query = db
            .query::<LogHourRow>()
            .filter(
                "`StationId` = ? AND `LogListId` = ? AND `HourStartUtc` >= ? AND `HourStartUtc` < ?",
                params![station_id, log_list_id, from_utc, to_utc],
            )
            .order_by("`HourStartUtc`");
        if include_entries {
            query = query.include();
        }
        Ok(query.to_list().await?.iter().map(mapping::log_hour_dto).collect())
    }

    /// Tout ce que la rotation d'une station prend en compte a l'instant donne : le bouche-trou et le secours tirent comme la generation.
    pub async fn load_rotation(&self, station_id: i32, at_utc: DateTime) -> Result<RotationSnapshot> {
        let hour = floor_hour(utc(at_utc));
        let mut db = self.db.context();
        let scope = Scope {
            station_id,
            from_utc: hour,
            to_utc: hour + TimeDelta::hours(1),
            ..Scope::default()
        };
        let ctx = Context::load(&mut db, scope).await?;
        let (hour_clock, hour_template) = ctx.sources(hour);
        let GenerationContext {
            catalog,
            history,
            rules,
            category_rules,
            templates,
            time_zone,
            ..
        } = ctx.generation;
        Ok(RotationSnapshot {
            catalog,
            history,
            rules,
            category_rules,
            time_zone,
            hour_clock,
            hour_template,
            templates,
        })
    }
}

/// [`SchedulingService::simulate`] sur un contexte donne : dans une transaction en cours (lot de modifications applique puis annule), la simulation voit ce qu'elle
/// ecrirait.
pub async fn simulate(
    db: &mut RadioDbContext,
    station_id: i32,
    from_utc: DateTime,
    to_utc: DateTime,
    seed: Option<i32>,
) -> Result<Vec<SimulatedHour>> {
    let (from_utc, to_utc) = (floor_hour(utc(from_utc)), utc(to_utc));
    let hours: Vec<DateTime> = hour_starts(from_utc, to_utc).collect();
    let scope = Scope {
        station_id,
        from_utc,
        to_utc,
        replaced_hours: &hours,
        ..Scope::default()
    };
    let mut ctx = Context::load(db, scope).await?;
    ctx.generation.rng = DotnetRandom::with_seed(seed);
    let mut engine = Engine::new(ctx);
    let mut result = Vec::with_capacity(hours.len());
    for hour in hours {
        tokio::task::yield_now().await;
        let (clock, template) = engine.sources(hour);
        let plan = engine.generate(hour, clock.clone(), template.clone(), MAIN, &ScreenPlan::default());
        result.push(SimulatedHour {
            hour_start_utc: hour,
            clock: clock.map(|c| c.code.clone()),
            sequence: template.map(|t| t.code.clone()),
            entries: plan.entries.len(),
            music_entries: plan.entries.iter().filter(|e| e.kind == ItemKind::Music).count(),
            air_ms: plan.entries.iter().map(|e| i64::from(e.air_length_ms.max(0))).sum(),
            planned_ms: plan.planned_ms,
            delta_ms: plan.delta_ms,
            conflicts: plan.conflicts,
        });
    }
    Ok(result)
}

/// Le generateur et la grille qui le nourrit.
struct Engine {
    generator: LogGenerator,
    clocks: HashMap<i32, Arc<Clock>>,
    grid: GridResolver,
    target_ms: i32,
}

impl Engine {
    /// Le dernier element d'avant la periode ouvre la suite.
    fn new(ctx: Context) -> Self {
        let Context {
            generation,
            clocks,
            grid,
            target_ms,
            previous,
        } = ctx;
        Engine {
            generator: LogGenerator {
                previous_music: previous.clone().filter(|c| c.kind == ItemKind::Music),
                previous,
                ..LogGenerator::new(generation)
            },
            clocks,
            grid,
            target_ms,
        }
    }

    fn sources(&self, hour: DateTime) -> (Option<Arc<Clock>>, Option<Arc<MusicTemplate>>) {
        let cell = self.grid.resolve(hour).cell;
        let clock = cell.clock_id.and_then(|id| self.clocks.get(&id)).cloned();
        (
            clock,
            cell.music_template_id.and_then(|id| self.generator.ctx.templates.get(&id)).cloned(),
        )
    }

    fn generate(
        &mut self,
        hour: DateTime,
        clock: Option<Arc<Clock>>,
        grid_template: Option<Arc<MusicTemplate>>,
        list_id: i32,
        screens: &ScreenPlan,
    ) -> HourPlan {
        let request = HourRequest {
            hour_start_utc: hour,
            clock,
            grid_template,
            log_list_id: list_id,
            target_ms: Some(self.target_ms),
            screens: &screens.for_hour(hour, &[]),
            resume: None,
        };
        compute(|| self.generator.generate_hour(request))
    }
}

/// Partage les heures d'une liste entre celles a tirer et celles a laisser telles quelles (chargees, gardees, avec des voix enregistrees).
async fn select_hours(
    db: &mut RadioDbContext,
    hours: &[DateTime],
    existing: &HashMap<DateTime, LogHourRow>,
    options: &GenerationOptions,
    list_id: i32,
) -> Result<Selection, DbError> {
    // Heures principales vides, jamais retouchees ni chargees (generees avant que la grille ait des horloges, par exemple a la creation de la station) : manquantes
    // pour une generation qui n'ecrase rien (nuit, chargement), sinon elles bloqueraient la programmation pour de bon.
    let empty = if !options.overwrite && list_id == MAIN {
        empty_hour_ids(db, existing.values()).await?
    } else {
        HashSet::new()
    };
    // Voix enregistrees (complement ADR-0014 du 2026-11-02) : emplacements remplis, voix libres, voix posees. Une heure qui en porte n'est jamais ecrasee, quelle
    // que soit l'option « conserver les heures modifiées » : le travail de l'animateur ne se perd pas par une generation.
    let rewritable = |h: &&LogHourRow| if options.overwrite { h.state != 1 } else { empty.contains(&h.id) };
    let voices = recorded_voices(db, existing.values().filter(rewritable).map(|h| h.id).collect()).await?;
    let mut selection = Selection::default();
    let keep = |s: &mut Selection, severity, hour_start_utc, message: String, advice: Option<&str>, detail: String| {
        s.skipped += 1;
        let kind = ScheduleConflictKind::HourLocked;
        s.conflicts.push(ScheduleConflictDto {
            kind,
            severity,
            hour_start_utc,
            position: None,
            message,
            advice: Some(advice.map_or_else(|| schedule_conflict_text::default_advice(kind, Some(severity)), str::to_owned)),
            detail: Some(detail),
        });
    };
    for hour in hours.iter().copied() {
        let Some(row) = existing.get(&hour) else {
            selection.to_generate.push(hour);
            continue;
        };
        if row.state == 1 {
            keep(
                &mut selection,
                ConflictSeverity::Warning,
                hour,
                "Cette heure est déjà chargée dans la playlist d'antenne : elle n'a pas été regénérée.".to_owned(),
                None,
                format!("état {} (chargée) · liste {list_id} · v{}", row.state, row.version),
            );
            continue;
        }
        if !options.overwrite {
            if !empty.contains(&row.id) {
                selection.skipped += 1;
                continue;
            }
            selection.empty.insert(hour);
        }
        if let Some((count, what)) = voices.get(&row.id) {
            let voices = if *count == 1 {
                "une voix enregistrée".to_owned()
            } else {
                format!("{count} voix enregistrées")
            };
            keep(
                &mut selection,
                ConflictSeverity::Info,
                hour,
                format!("Cette heure contient {voices} ({what}) : elle a été conservée telle quelle."),
                Some(
                    "Rien à faire si la programmation de l'heure convient. Pour la regénérer, videz ses emplacements voice track et retirez ses voix (Programmation), puis relancez la génération.",
                ),
                format!(
                    "{count} voix enregistrée(s) · {what} · liste {list_id} · v{} · modifiée par {}",
                    row.version,
                    row.edited_by.as_deref().unwrap_or("génération")
                ),
            );
            continue;
        }
        if options.keep_manual && row.is_manually_edited {
            keep(
                &mut selection,
                ConflictSeverity::Info,
                hour,
                "Cette heure a été modifiée à la main : elle a été conservée telle quelle.".to_owned(),
                None,
                format!(
                    "modifiée par {} · v{} · option « conserver les heures modifiées à la main »",
                    row.edited_by.as_deref().unwrap_or("opérateur"),
                    row.version
                ),
            );
            continue;
        }
        selection.to_generate.push(hour);
    }
    Ok(selection)
}

/// Heures sans aucune ligne, ni chargees ni modifiees a la main : a regenerer meme quand on n'ecrase rien.
async fn empty_hour_ids(db: &mut RadioDbContext, rows: impl Iterator<Item = &LogHourRow>) -> Result<HashSet<i64>, DbError> {
    let mut ids: HashSet<i64> = rows.filter(|r| r.state == 0 && !r.is_manually_edited).map(|r| r.id).collect();
    if !ids.is_empty() {
        let within = params![list(ids.iter().copied())];
        let filled: Vec<i64> = db
            .query::<LogEntryRow>()
            .filter("`LogHourId` IN ?", within)
            .columns("DISTINCT `LogHourId`")
            .await?;
        filled.iter().for_each(|id| {
            ids.remove(id);
        });
    }
    Ok(ids)
}

/// Voix enregistrees des heures donnees (complement ADR-0014 du 2026-11-02), par heure : nombre et resume lisible (« 2 emplacements remplis, 1 voix libre »). Une
/// seule requete ; heures sans voix absentes.
async fn recorded_voices(db: &mut RadioDbContext, hour_ids: Vec<i64>) -> Result<HashMap<i64, (usize, String)>, DbError> {
    if hour_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = db
        .query::<LogEntryRow>()
        .filter("`LogHourId` IN ?", params![list(hour_ids)])
        .filter(voice_slot_columns::RECORDED_VOICE_SQL, params![])
        .columns::<(i64, bool, bool, bool)>(
            "`LogHourId`, `VoiceSlotMs` IS NOT NULL, `Kind` = 6 AND `MediaItemId` IS NOT NULL, `OverlayFilePath` IS NOT NULL AND `OverlayFilePath` <> ''",
        )
        .await?;
    let mut counts: HashMap<i64, [usize; 3]> = HashMap::new();
    for (hour, slot, voice, over) in rows {
        let [slots, free, overlays] = counts.entry(hour).or_default();
        *slots += usize::from(slot);
        *free += usize::from(!slot && voice);
        *overlays += usize::from(over);
    }
    let words = [
        ("emplacement rempli", "emplacements remplis"),
        ("voix libre", "voix libres"),
        ("voix posée", "voix posées"),
    ];
    let summary = |(hour, counts): (i64, [usize; 3])| {
        let parts = counts
            .iter()
            .zip(words)
            .filter(|(n, _)| **n > 0)
            .map(|(n, (one, many))| format!("{n} {}", if *n == 1 { one } else { many }));
        let parts: Vec<String> = parts.collect();
        (hour, (counts.iter().sum(), parts.join(", ")))
    };
    Ok(counts.into_iter().map(summary).collect())
}
