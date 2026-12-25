//! Campagnes publicitaires.

use std::collections::HashMap;

use chrono::Days;
use radio_contracts::{AdCampaignDto, AdCampaignPlayDto, AdCampaignReportDto, AdCampaignSlotDto, DateTime, DateTimeKind, text};
use radio_server_data::{AdCampaign, AdCampaignSlot, AsRunEntry, LogList, MediaItem, Station, list, params};

use super::SchedulingService;
use crate::error::CoreError;
use crate::grid_time::{find_time_zone, floor_hour};
use crate::scheduling::error::Result;
use crate::scheduling::grid_resolver::hour_starts;
use crate::support::{count32, distinct};

impl SchedulingService {
    /// Campagnes de la station ; sans `include_ended`, celles finies avant hier sont omises.
    pub async fn campaigns(&self, station_id: i32, include_ended: bool) -> Result<Vec<AdCampaignDto>> {
        let mut db = self.db.context();
        let cutoff = DateTime::utc_now().date() - Days::new(1);
        let rows = db
            .query::<AdCampaign>()
            .filter("`StationId` = ?", params![station_id])
            .filter_if(!include_ended, "`EndDate` >= ?", params![cutoff])
            .order_by("`IsActive` DESC, `EndDate`, `Name`")
            .include()
            .to_list()
            .await?;
        let spots = list(rows.iter().map(|r| r.media_item_id));
        let media: HashMap<i64, (String, i32)> = db
            .query::<MediaItem>()
            .filter("`Id` IN ?", params![spots])
            .columns::<(i64, String, i32)>("`Id`, `Title`, `DurationMs`")
            .await?
            .into_iter()
            .map(|(id, title, duration)| (id, (title, duration)))
            .collect();
        Ok(rows.iter().map(|r| campaign_dto(r, media.get(&r.media_item_id).cloned())).collect())
    }

    /// Cree (Id 0) ou remplace une campagne et toute sa grille de passages.
    pub async fn save_campaign(&self, dto: &AdCampaignDto) -> Result<AdCampaignDto> {
        if text::is_blank(Some(&dto.name)) {
            return Err(CoreError::argument("Nom de campagne obligatoire."));
        }
        if dto.end_date < dto.start_date {
            return Err(CoreError::argument("La fin de campagne précède son début."));
        }
        for s in &dto.slots {
            if !(0..=6).contains(&s.day_of_week) || !(0..=23).contains(&s.hour) {
                return Err(CoreError::Argument(format!(
                    "Passage invalide : jour {}, heure {}.",
                    s.day_of_week, s.hour
                )));
            }
            if !(1..=10).contains(&s.count) {
                return Err(CoreError::argument("Nombre de passages par écran entre 1 et 10."));
            }
        }
        let mut db = self.db.context();
        let media = db
            .query::<MediaItem>()
            .filter("`Id` = ? AND `StationId` = ?", params![dto.media_item_id, dto.station_id])
            .column::<(String, i32)>("`Title`, `DurationMs`")
            .await?;
        let Some(media) = media else {
            return Err(CoreError::Argument(format!(
                "Spot #{} introuvable dans la médiathèque de la station.",
                dto.media_item_id
            )));
        };
        let lists: Vec<i32> = distinct(&dto.slots.iter().map(|s| s.log_list_id).filter(|l| *l != 0).collect::<Vec<_>>());
        if !lists.is_empty() {
            let known: Vec<i32> = db
                .query::<LogList>()
                .filter("`StationId` = ? AND `Id` IN ?", params![dto.station_id, list(&lists)])
                .columns("`Id`")
                .await?;
            let missing: Vec<String> = lists.iter().filter(|l| !known.contains(l)).map(i32::to_string).collect();
            if !missing.is_empty() {
                return Err(CoreError::Argument(format!(
                    "Écran (liste de log) inconnu : #{}",
                    missing.join(", #")
                )));
            }
        }
        let existing = match dto.id {
            1.. => {
                let query = db
                    .query::<AdCampaign>()
                    .filter("`Id` = ? AND `StationId` = ?", params![dto.id, dto.station_id]);
                query.include().tracked_first().await?
            }
            _ => None,
        };
        // Un passage par (ecran, jour, heure), dans l'ordre recu ; les doublons s'additionnent.
        let mut slots: Vec<AdCampaignSlot> = Vec::new();
        for s in &dto.slots {
            match slots
                .iter_mut()
                .find(|o| (o.log_list_id, o.day_of_week, o.hour) == (s.log_list_id, s.day_of_week, s.hour))
            {
                Some(same) => same.count = (same.count + s.count).min(10),
                None => slots.push(AdCampaignSlot {
                    day_of_week: s.day_of_week,
                    hour: s.hour,
                    log_list_id: s.log_list_id,
                    count: s.count,
                    ..AdCampaignSlot::default()
                }),
            }
        }
        let trimmed = |t: &Option<String>| t.as_deref().filter(|t| !text::is_blank(Some(t))).map(|t| t.trim().to_owned());
        let apply = |row: &mut AdCampaign| {
            row.name = dto.name.trim().to_owned();
            row.advertiser = trimmed(&dto.advertiser);
            row.media_item_id = dto.media_item_id;
            row.start_date = dto.start_date;
            row.end_date = dto.end_date;
            row.priority = dto.priority;
            row.is_active = dto.is_active;
            row.notes = trimmed(&dto.notes);
        };
        let saved = match existing {
            Some(mut row) => {
                let old = std::mem::take(&mut row.slots);
                slots.iter_mut().for_each(|s| s.ad_campaign_id = row.id);
                apply(&mut row);
                let mut save = db.save();
                save.remove_range(&old).update(&mut row).add_range(&mut slots);
                save.commit().await?;
                AdCampaign { slots, ..row.into_inner() }
            }
            None => {
                let mut row = AdCampaign {
                    station_id: dto.station_id,
                    slots,
                    ..AdCampaign::default()
                };
                apply(&mut row);
                db.add(&mut row).await?;
                row
            }
        };
        Ok(campaign_dto(&saved, Some(media)))
    }

    pub async fn delete_campaign(&self, station_id: i32, campaign_id: i32) -> Result<bool> {
        let mut db = self.db.context();
        let row = db
            .query::<AdCampaign>()
            .filter("`Id` = ? AND `StationId` = ?", params![campaign_id, station_id])
            .first()
            .await?;
        let Some(row) = row else { return Ok(false) };
        db.remove(&row).await?;
        Ok(true)
    }

    /// Preuve de passage : reservations de la periode (grille × jours de la campagne, heure locale) et passages reels du spot d'apres l'as-run.
    pub async fn campaign_report(
        &self,
        station_id: i32,
        campaign_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
    ) -> Result<AdCampaignReportDto> {
        let mut db = self.db.context();
        let query = db
            .query::<AdCampaign>()
            .filter("`Id` = ? AND `StationId` = ?", params![campaign_id, station_id]);
        let Some(c) = query.include().first().await? else {
            return Err(CoreError::Argument(format!("Campagne #{campaign_id} inconnue")));
        };
        let zone = db
            .query::<Station>()
            .filter("`Id` = ?", params![station_id])
            .column::<String>("`TimeZone`")
            .await?;
        let tz = find_time_zone(zone.as_deref());
        let title = db
            .query::<MediaItem>()
            .filter("`Id` = ?", params![c.media_item_id])
            .column::<String>("`Title`")
            .await?;
        let (from_utc, to_utc) = (from_utc.with_kind(DateTimeKind::Utc), to_utc.with_kind(DateTimeKind::Utc));
        let booked = hour_starts(floor_hour(from_utc), to_utc)
            .map(|hour| hour.in_zone(tz))
            .filter(|local| (c.start_date..=c.end_date).contains(&local.date()))
            .flat_map(|local| {
                let at = (local.day_of_week(), local.hour() as i32);
                c.slots.iter().filter(move |s| (s.day_of_week, s.hour) == at)
            })
            .map(|s| s.count)
            .sum();
        let plays: Vec<AdCampaignPlayDto> = db
            .query::<AsRunEntry>()
            .filter(
                "`StationId` = ? AND `MediaItemId` = ? AND `StartedAtUtc` >= ? AND `StartedAtUtc` < ?",
                params![station_id, c.media_item_id, from_utc, to_utc],
            )
            .order_by("`StartedAtUtc`")
            .to_list()
            .await?
            .into_iter()
            .map(|a| AdCampaignPlayDto {
                started_at_utc: a.started_at_utc,
                played_ms: a.played_ms,
                source: a.source,
                note: a.note,
            })
            .collect();
        Ok(AdCampaignReportDto {
            campaign_id: c.id,
            name: c.name,
            media_item_id: c.media_item_id,
            media_title: title.unwrap_or_else(|| format!("#{}", c.media_item_id)),
            from_utc,
            to_utc,
            booked,
            played: count32(plays.len() as i64),
            plays,
        })
    }
}

fn campaign_dto(c: &AdCampaign, media: Option<(String, i32)>) -> AdCampaignDto {
    let mut slots: Vec<AdCampaignSlotDto> = c
        .slots
        .iter()
        .map(|s| AdCampaignSlotDto {
            day_of_week: s.day_of_week,
            hour: s.hour,
            log_list_id: s.log_list_id,
            count: s.count,
        })
        .collect();
    slots.sort_by_key(|s| (s.log_list_id, s.day_of_week, s.hour));
    let (media_title, media_duration_ms) = media.unzip();
    AdCampaignDto {
        id: c.id,
        station_id: c.station_id,
        name: c.name.clone(),
        advertiser: c.advertiser.clone(),
        media_item_id: c.media_item_id,
        start_date: c.start_date,
        end_date: c.end_date,
        priority: c.priority,
        is_active: c.is_active,
        notes: c.notes.clone(),
        slots,
        media_title,
        media_duration_ms,
    }
}
