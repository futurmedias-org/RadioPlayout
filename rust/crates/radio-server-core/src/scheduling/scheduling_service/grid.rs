//! Grille hebdomadaire, exceptions de date, listes de log et regles de rotation.

use std::collections::HashSet;

use chrono::NaiveDate;
use radio_contracts::{
    CategoryRuleDto, ClockSlotKind, GridAssignmentDto, GridExceptionDto, LogListDto, RotationRulesDto, grid_rotation, sync_domains, text,
};
use radio_server_data::{
    Category, CategoryRule, Clock, ClockSlot, GridAssignment, GridException, LogEntryRow, LogHourRow, LogList, RadioDbContext,
    RotationRules, Tracked, list, params, sync_versions, transaction,
};

use super::SchedulingService;
use super::clocks::{lock_station_clocks, lock_templates};
use crate::error::CoreError;
use crate::scheduling::error::{Result, SchedulingError};
use crate::scheduling::log_generator::HOUR_MS;

/// Lignes d'une heure principale planifiee.
const IN_PLANNED_HOUR: &str = "`StationId` = ? AND `ScreenListId` = ? AND `LogHourId` IN (SELECT `Id` FROM `LogHours` WHERE `State` = 0)";

impl SchedulingService {
    /// Ecrit des cases de grille (jour de semaine, heure locale, rotation, liste). Les cases non citees sont conservees ; `clock_id` = 0 efface la case. Les
    /// sequences posees sont verrouillees jusqu'a l'ecriture : une suppression simultanee attend, ou fait refuser la case.
    pub async fn set_grid(&self, station_id: i32, cells: &[GridAssignmentDto]) -> Result<()> {
        set_grid(&mut self.db.context(), station_id, cells).await
    }

    /// Cases de la grille d'une liste (`None` = toutes les listes), toutes rotations confondues.
    pub async fn grid(&self, station_id: i32, log_list_id: Option<i32>) -> Result<Vec<GridAssignmentDto>> {
        let mut db = self.db.context();
        let rows = db
            .query::<GridAssignment>()
            .filter("`StationId` = ?", params![station_id])
            .filter_if(log_list_id.is_some(), "`LogListId` = ?", params![log_list_id])
            .order_by("`LogListId`, `DayOfWeek`, `Hour`, `Rotation`")
            .to_list()
            .await?;
        let cell = |g: GridAssignment| GridAssignmentDto {
            day_of_week: g.day_of_week,
            hour: g.hour,
            clock_id: g.clock_id,
            rotation: g.rotation,
            log_list_id: g.log_list_id,
            music_template_id: g.music_template_id,
        };
        Ok(rows.into_iter().map(cell).collect())
    }

    /// Copie toutes les cases d'un jour de semaine vers un autre (memes rotations), pour une liste.
    pub async fn copy_day(&self, station_id: i32, from_day: i32, to_day: i32, log_list_id: i32) -> Result<()> {
        if !(0..=6).contains(&from_day) || !(0..=6).contains(&to_day) {
            return Err(CoreError::argument("Jour de semaine invalide"));
        }
        let source = self.grid(station_id, Some(log_list_id)).await?;
        let erased = grid_rotation::all().iter().flat_map(|rotation| {
            (0..24).map(move |hour| GridAssignmentDto {
                day_of_week: to_day,
                hour,
                rotation: rotation.clone(),
                log_list_id,
                ..GridAssignmentDto::default()
            })
        });
        let copied = source
            .into_iter()
            .filter(|g| g.day_of_week == from_day)
            .map(|g| GridAssignmentDto { day_of_week: to_day, ..g });
        self.set_grid(station_id, &erased.chain(copied).collect::<Vec<_>>()).await
    }

    // ------------------------------------------------------------------ listes de log separees (0 = principale, jamais stockee)

    /// Les listes de la station, la principale en tete.
    pub async fn lists(&self, station_id: i32) -> Result<Vec<LogListDto>> {
        let mut db = self.db.context();
        let rows = db
            .query::<LogList>()
            .filter("`StationId` = ?", params![station_id])
            .order_by("`SortOrder`, `Code`")
            .to_list()
            .await?;
        Ok(std::iter::once(LogListDto::main(station_id))
            .chain(rows.iter().map(list_dto))
            .collect())
    }

    /// Cree (Id 0, ou code nouveau) ou remplace une liste separee. Le code est compare sous sa forme enregistree (sans espaces autour, en capitales) : « ecran15 »
    /// designe la liste ECRAN15, et « main » reste reserve.
    pub async fn save_list(&self, dto: &LogListDto) -> Result<LogListDto> {
        let code = text::upper(dto.code.trim());
        if dto.id == LogListDto::MAIN_ID && code == "MAIN" {
            return Err(CoreError::argument("La liste principale ne se modifie pas."));
        }
        if code.is_empty() || text::len(&dto.code) > 32 {
            return Err(CoreError::argument("Code de liste obligatoire (32 caractères max)."));
        }
        if code == "MAIN" {
            return Err(CoreError::argument("Le code MAIN est réservé à la liste principale."));
        }
        if dto.insert_offset_min.is_some_and(|o| !(0..=59).contains(&o)) {
            return Err(CoreError::argument("La minute d'insertion doit être entre 0 et 59."));
        }
        if dto.target_ms.is_some_and(|t| !(1..=HOUR_MS).contains(&t)) {
            return Err(CoreError::argument("La durée cible d'un écran est entre 1 s et 60 min."));
        }
        let mut db = self.db.context();
        let query = db.query::<LogList>().filter("`StationId` = ?", params![dto.station_id]);
        let existing = if dto.id > 0 {
            query.filter("`Id` = ?", params![dto.id]).tracked_first().await?
        } else {
            query.filter("`Code` = ?", params![&code]).tracked_first().await?
        };
        let apply = |row: &mut LogList| {
            row.name = if text::is_blank(Some(&dto.name)) {
                code.clone()
            } else {
                dto.name.trim().to_owned()
            };
            row.code.clone_from(&code);
            row.insert_offset_min = dto.insert_offset_min;
            row.sort_order = dto.sort_order;
            row.target_ms = dto.target_ms;
        };
        match existing {
            Some(mut row) => {
                apply(&mut row);
                db.update(&mut row).await?;
                Ok(list_dto(&row))
            }
            None => {
                let mut row = LogList {
                    station_id: dto.station_id,
                    ..LogList::default()
                };
                apply(&mut row);
                db.add(&mut row).await?;
                Ok(list_dto(&row))
            }
        }
    }

    /// Supprime une liste et tout ce qui lui appartient (grille, exceptions, heures planifiees ; les horloges repassent en liste principale).
    pub async fn delete_list(&self, station_id: i32, list_id: i32) -> std::result::Result<bool, SchedulingError> {
        if list_id == LogListDto::MAIN_ID {
            return Err(CoreError::argument("La liste principale ne se supprime pas.").into());
        }
        let mut db = self.db.context();
        let row = db
            .query::<LogList>()
            .filter("`Id` = ? AND `StationId` = ?", params![list_id, station_id])
            .first()
            .await?;
        let Some(row) = row else { return Ok(false) };
        // Ecrans dans l'heure : les heures principales planifiees qui integrent cet ecran perdent ses lignes (duree recalculee ensuite).
        let copied_hours = db
            .query::<LogHourRow>()
            .filter(
                "`State` = 0 AND `Id` IN (SELECT `LogHourId` FROM `LogEntries` WHERE `StationId` = ? AND `ScreenListId` = ?)",
                params![station_id, list_id],
            )
            .columns::<radio_contracts::DateTime>("`HourStartUtc`")
            .await?;
        transaction!(db, {
            // Les lignes des horloges d'abord, avant leurs creneaux et avant la mise a jour de leur liste : l'ordre d'un enregistrement d'horloge (save_clock),
            // sinon les deux s'interbloquent.
            let clocks = lock_station_clocks(&mut db, station_id).await?;
            let of_list = params![station_id, list_id];
            db.query::<LogEntryRow>().filter(IN_PLANNED_HOUR, of_list.clone()).delete().await?;
            db.query::<ClockSlot>()
                .filter(
                    "`ClockId` IN ? AND `Kind` = ? AND `LogListId` = ?",
                    params![list(clocks), ClockSlotKind::ListInsert, list_id],
                )
                .delete()
                .await?;
            let owned = "`StationId` = ? AND `LogListId` = ?";
            db.query::<GridAssignment>().filter(owned, of_list.clone()).delete().await?;
            db.query::<GridException>().filter(owned, of_list.clone()).delete().await?;
            let hours = db
                .query::<LogHourRow>()
                .filter(owned, of_list.clone())
                .columns::<i64>("`Id`")
                .await?;
            db.query::<LogEntryRow>()
                .filter("`LogHourId` IN ?", params![list(&hours)])
                .delete()
                .await?;
            db.query::<LogHourRow>().filter("`Id` IN ?", params![list(&hours)]).delete().await?;
            db.query::<Clock>()
                .filter(owned, of_list)
                .update("`LogListId` = 0", params![])
                .await?;
            // Les suppressions d'ensemble ne sont pas suivies : les domaines touches sont signales a la main (ADR-0048).
            let domains = [sync_domains::GRID, sync_domains::CLOCKS, sync_domains::LOG, sync_domains::VOICE];
            sync_versions::mark_changed(&mut db, station_id, &domains).await;
            db.remove(&row).await?;
            Ok::<_, CoreError>(())
        })?;
        if let (Some(first), Some(last)) = (copied_hours.iter().min(), copied_hours.iter().max()) {
            self.retime_main_hours(station_id, *first, last.add_ms(HOUR_MS.into()), &HashSet::new())
                .await?;
        }
        Ok(true)
    }

    // ------------------------------------------------------------------ exceptions de date

    /// Ajoute ou remplace une exception de date ; sa sequence est verrouillee jusqu'a l'ecriture, comme pour la grille.
    pub async fn add_exception(&self, station_id: i32, dto: &GridExceptionDto) -> Result<GridExceptionDto> {
        add_exception(&mut self.db.context(), station_id, dto).await
    }

    pub async fn exceptions(&self, station_id: i32, from: Option<NaiveDate>, log_list_id: Option<i32>) -> Result<Vec<GridExceptionDto>> {
        let mut db = self.db.context();
        let rows = db
            .query::<GridException>()
            .filter("`StationId` = ?", params![station_id])
            .filter_if(from.is_some(), "`Date` >= ?", params![from])
            .filter_if(log_list_id.is_some(), "`LogListId` = ?", params![log_list_id])
            .order_by("`Date`, `Hour`")
            .to_list()
            .await?;
        Ok(rows.iter().map(exception_dto).collect())
    }

    pub async fn delete_exception(&self, station_id: i32, exception_id: i32) -> Result<bool> {
        let mut db = self.db.context();
        let row = db
            .query::<GridException>()
            .filter("`Id` = ? AND `StationId` = ?", params![exception_id, station_id])
            .first()
            .await?;
        let Some(row) = row else { return Ok(false) };
        db.remove(&row).await?;
        Ok(true)
    }

    // ------------------------------------------------------------------ regles de rotation

    pub async fn rules(&self, station_id: i32) -> Result<RotationRulesDto> {
        Ok(rotation_rules(&mut self.db.context(), station_id).await?.to_dto())
    }

    pub async fn save_rules(&self, station_id: i32, dto: &RotationRulesDto) -> Result<()> {
        let positive = [
            dto.artist_separation_min,
            dto.title_separation_min,
            dto.album_separation_min,
            dto.track_separation_min,
            dto.max_penalty,
            dto.track_penalty,
            dto.title_penalty,
            dto.artist_penalty,
            dto.album_penalty,
            dto.energy_penalty,
            dto.hour_tolerance_sec,
        ];
        if positive.iter().any(|v| *v < 0) {
            return Err(CoreError::argument(
                "Les séparations, pénalités et tolérances sont positives ou nulles.",
            ));
        }
        if !(1..=100).contains(&dto.random_window_percent) {
            return Err(CoreError::argument("La fenêtre de tirage est entre 1 et 100 %."));
        }
        let mut db = self.db.context();
        let mut fresh = RotationRules::from_dto(station_id, dto);
        match db
            .query::<RotationRules>()
            .filter("`StationId` = ?", params![station_id])
            .tracked_first()
            .await?
        {
            Some(mut row) => {
                *row = fresh;
                db.update(&mut row).await?;
            }
            None => db.add(&mut fresh).await?,
        }
        Ok(())
    }

    /// Surcharges par categorie de la station (seulement celles qui existent).
    pub async fn category_rules(&self, station_id: i32) -> Result<Vec<CategoryRuleDto>> {
        let mut db = self.db.context();
        let rows = db
            .query::<CategoryRule>()
            .filter(
                "`CategoryId` IN (SELECT `Id` FROM `Categories` WHERE `StationId` = ?)",
                params![station_id],
            )
            .order_by("`CategoryId`")
            .to_list()
            .await?;
        Ok(rows.iter().map(CategoryRule::to_dto).collect())
    }

    /// Ecrit une surcharge (toutes valeurs nulles = la surcharge est retiree).
    pub async fn save_category_rule(&self, dto: &CategoryRuleDto) -> Result<()> {
        let values = [
            dto.title_separation_min,
            dto.artist_separation_min,
            dto.track_separation_min,
            dto.album_separation_min,
            dto.max_penalty,
            dto.max_per_hour,
        ];
        if values.iter().flatten().any(|v| *v < 0) {
            return Err(CoreError::argument(
                "Les séparations, plafonds et budgets de pénalité sont positifs ou nuls.",
            ));
        }
        let mut db = self.db.context();
        if !db.query::<Category>().filter("`Id` = ?", params![dto.category_id]).any().await? {
            return Err(CoreError::Argument(format!("Catégorie #{} inconnue", dto.category_id)));
        }
        let existing = db
            .query::<CategoryRule>()
            .filter("`CategoryId` = ?", params![dto.category_id])
            .tracked_first()
            .await?;
        let mut fresh = CategoryRule {
            category_id: dto.category_id,
            title_separation_min: dto.title_separation_min,
            artist_separation_min: dto.artist_separation_min,
            max_per_hour: dto.max_per_hour,
            track_separation_min: dto.track_separation_min,
            album_separation_min: dto.album_separation_min,
            max_penalty: dto.max_penalty,
        };
        match existing {
            Some(row) if fresh.is_empty() => db.remove(row.original()).await?,
            None if fresh.is_empty() => {}
            Some(mut row) => {
                *row = fresh;
                db.update(&mut row).await?;
            }
            None => db.add(&mut fresh).await?,
        }
        Ok(())
    }
}

/// Regles de la station, ou les valeurs par defaut du metier.
pub(super) async fn rotation_rules(
    db: &mut RadioDbContext,
    station_id: i32,
) -> std::result::Result<RotationRules, radio_server_data::DbError> {
    let row = db
        .query::<RotationRules>()
        .filter("`StationId` = ?", params![station_id])
        .first()
        .await?;
    Ok(row.unwrap_or_else(|| RotationRules {
        station_id,
        ..RotationRules::default()
    }))
}

/// [`SchedulingService::set_grid`] sur un contexte donne : se joint a la transaction ouverte, s'il y en a une.
pub async fn set_grid(db: &mut RadioDbContext, station_id: i32, cells: &[GridAssignmentDto]) -> Result<()> {
    transaction!(db, {
        let cited = cells.iter().filter(|c| c.clock_id != 0).filter_map(|c| c.music_template_id);
        let templates = lock_templates(db, station_id, cited).await?;
        write_grid(db, station_id, cells, &templates).await
    })
}

async fn write_grid(db: &mut RadioDbContext, station_id: i32, cells: &[GridAssignmentDto], templates: &HashSet<i32>) -> Result<()> {
    let of_station = params![station_id];
    let mut kept: Vec<Tracked<GridAssignment>> = db
        .query::<GridAssignment>()
        .filter("`StationId` = ?", of_station.clone())
        .tracked_list()
        .await?;
    let clocks: Vec<i32> = db
        .query::<Clock>()
        .filter("`StationId` = ?", of_station.clone())
        .columns("`Id`")
        .await?;
    let lists: Vec<i32> = db.query::<LogList>().filter("`StationId` = ?", of_station).columns("`Id`").await?;
    let (mut added, mut removed) = (Vec::<GridAssignment>::new(), Vec::new());
    for cell in cells {
        let refused = if !(0..=6).contains(&cell.day_of_week) || !(0..=23).contains(&cell.hour) {
            Some(format!("Case de grille invalide : jour {}, heure {}", cell.day_of_week, cell.hour))
        } else if !grid_rotation::is_valid(Some(&cell.rotation)) {
            Some(format!("Rotation inconnue : {}", cell.rotation))
        } else if cell.log_list_id != LogListDto::MAIN_ID && !lists.contains(&cell.log_list_id) {
            Some(format!("Liste de log #{} inconnue pour cette station", cell.log_list_id))
        } else if cell.clock_id != 0 && !clocks.contains(&cell.clock_id) {
            Some(format!("Horloge #{} inconnue pour cette station", cell.clock_id))
        } else {
            let unknown = cell.music_template_id.filter(|t| cell.clock_id != 0 && !templates.contains(t));
            unknown.map(|t| format!("Séquence musicale #{t} inconnue pour cette station"))
        };
        if let Some(refused) = refused {
            return Err(CoreError::Argument(refused));
        }
        let rotation = cell.rotation.to_lowercase();
        let same = |g: &GridAssignment| {
            g.day_of_week == cell.day_of_week && g.hour == cell.hour && g.log_list_id == cell.log_list_id && g.rotation == rotation
        };
        let (old, new) = (kept.iter().position(|g| same(g)), added.iter().position(same));
        if cell.clock_id == 0 {
            match (old, new) {
                (Some(at), _) => removed.push(kept.remove(at).original().clone()),
                (None, Some(at)) => {
                    added.remove(at);
                }
                (None, None) => {}
            }
            continue;
        }
        let row: &mut GridAssignment = match (old, new) {
            (Some(at), _) => &mut kept[at],
            (None, Some(at)) => &mut added[at],
            (None, None) => {
                added.push(GridAssignment {
                    station_id,
                    day_of_week: cell.day_of_week,
                    hour: cell.hour,
                    rotation,
                    log_list_id: cell.log_list_id,
                    ..GridAssignment::default()
                });
                added.last_mut().expect("case ajoutee")
            }
        };
        row.clock_id = cell.clock_id;
        row.music_template_id = cell.music_template_id;
    }
    let mut save = db.save();
    save.remove_range(&removed).update_range(&mut kept).add_range(&mut added);
    save.commit().await?;
    Ok(())
}

/// [`SchedulingService::add_exception`] sur un contexte donne : se joint a la transaction ouverte, s'il y en a une.
pub async fn add_exception(db: &mut RadioDbContext, station_id: i32, dto: &GridExceptionDto) -> Result<GridExceptionDto> {
    transaction!(db, {
        let templates = lock_templates(db, station_id, dto.music_template_id).await?;
        if !db
            .query::<Clock>()
            .filter("`Id` = ? AND `StationId` = ?", params![dto.clock_id, station_id])
            .any()
            .await?
        {
            return Err(CoreError::Argument(format!(
                "Horloge #{} inconnue pour cette station",
                dto.clock_id
            )));
        }
        if let Some(unknown) = dto.music_template_id.filter(|t| !templates.contains(t)) {
            return Err(CoreError::Argument(format!(
                "Séquence musicale #{unknown} inconnue pour cette station"
            )));
        }
        let query = db
            .query::<GridException>()
            .filter(
                "`StationId` = ? AND `LogListId` = ? AND `Date` = ?",
                params![station_id, dto.log_list_id, dto.date],
            )
            .filter_if(dto.hour.is_some(), "`Hour` = ?", params![dto.hour])
            .filter_if(dto.hour.is_none(), "`Hour` IS NULL", params![]);
        let existing = query.tracked_first().await?;
        let apply = |row: &mut GridException| {
            row.clock_id = dto.clock_id;
            row.music_template_id = dto.music_template_id;
            row.note.clone_from(&dto.note);
        };
        match existing {
            Some(mut row) => {
                apply(&mut row);
                db.update(&mut row).await?;
                Ok(exception_dto(&row))
            }
            None => {
                let mut row = GridException {
                    station_id,
                    date: dto.date,
                    hour: dto.hour,
                    log_list_id: dto.log_list_id,
                    ..GridException::default()
                };
                apply(&mut row);
                db.add(&mut row).await?;
                Ok(exception_dto(&row))
            }
        }
    })
}

fn list_dto(l: &LogList) -> LogListDto {
    LogListDto {
        id: l.id,
        station_id: l.station_id,
        code: l.code.clone(),
        name: l.name.clone(),
        insert_offset_min: l.insert_offset_min,
        sort_order: l.sort_order,
        target_ms: l.target_ms,
    }
}

fn exception_dto(g: &GridException) -> GridExceptionDto {
    GridExceptionDto {
        id: g.id,
        date: g.date,
        hour: g.hour,
        clock_id: g.clock_id,
        note: g.note.clone(),
        log_list_id: g.log_list_id,
        music_template_id: g.music_template_id,
    }
}
