//! `campaigns`, `campaign add|book|unbook|remove|report|import`.

use radio_contracts::text::{eq_ignore_case, parse_int};
use radio_contracts::{AdCampaignDto, AdCampaignSlotDto};

use super::Program;
use super::format::{self, date, day_label, day_or_all, days, hours, import_lines, log_date, mm_ss, number, station_midnight, zoned};
use crate::error::{HostError, Result};

impl Program<'_> {
    pub(super) async fn print_campaigns(&self) -> Result<()> {
        let lists = self.scheduling.lists(self.station.id).await?;
        for c in self.scheduling.campaigns(self.station.id, self.cli.options.has("all")).await? {
            let state = if c.is_active { "active  " } else { "inactive" };
            let duration = c.media_duration_ms.map_or_else(|| "?".to_owned(), |ms| mm_ss(ms.into()));
            let title = c.media_title.as_deref().unwrap_or_default();
            let advertiser = c.advertiser.as_ref().map(|name| format!("  {name}")).unwrap_or_default();
            let (from, to, priority, weekly) = (c.start_date, c.end_date, c.priority, c.weekly_bookings());
            let spot = format!("spot #{} {title} ({duration})", c.media_item_id);
            say!(
                "{:>3}  {:<28} {state} {from} -> {to} prio {priority:>2}  {spot}  {weekly} passage(s)/semaine{advertiser}",
                c.id,
                c.name
            );
            for list_id in distinct(c.slots.iter().map(|slot| slot.log_list_id)) {
                let code = lists
                    .iter()
                    .find(|list| list.id == list_id)
                    .map_or_else(|| format!("#{list_id}"), |list| list.code.clone());
                let slots: Vec<_> = c.slots.iter().filter(|slot| slot.log_list_id == list_id).collect();
                let mut days = distinct(slots.iter().map(|slot| slot.day_of_week));
                days.sort_by_key(|day| (day + 6) % 7);
                let days: Vec<_> = days.into_iter().map(|day| describe_day(day, &slots)).collect();
                say!("      {code:<8} {}", days.join("  "));
            }
        }
        Ok(())
    }

    pub(super) async fn add_campaign(&self, name: &str) -> Result<()> {
        let options = self.cli.options;
        let spot = options.get("media").and_then(|id| id.trim().parse().ok());
        let media_item_id = spot.ok_or_else(|| HostError::argument("--media <id du spot> obligatoire (voir « search »)"))?;
        let day = |key: &str| {
            date(
                options
                    .get(key)
                    .ok_or_else(|| HostError::argument(format!("--{key} yyyy-MM-dd obligatoire")))?,
            )
        };
        let (start_date, end_date) = (day("from")?, day("to")?);
        let all = self.scheduling.campaigns(self.station.id, true).await?;
        let existing = all.into_iter().find(|c| eq_ignore_case(&c.name, name));
        let verb = if existing.is_none() { "creee" } else { "mise a jour" };
        let existing = existing.unwrap_or_default();
        let campaign = AdCampaignDto {
            id: existing.id,
            station_id: self.station.id,
            name: name.to_owned(),
            advertiser: options.owned("advertiser").or(existing.advertiser),
            media_item_id,
            start_date,
            end_date,
            priority: options.int("priority", existing.priority),
            is_active: !options.has("inactive"),
            notes: options.owned("notes").or(existing.notes),
            slots: existing.slots,
            ..Default::default()
        };
        let c = self.scheduling.save_campaign(&campaign).await?;
        let (from, to) = (log_date(c.start_date), log_date(c.end_date));
        tracing::info!(
            "Campagne {} (#{}) {verb} : spot #{}, {from} -> {to}, priorite {}",
            c.name,
            c.id,
            c.media_item_id,
            c.priority
        );
        Ok(())
    }

    /// Reserve ou libere les cases « jour × heure » d'une liste.
    pub(super) async fn book(&self, campaign: &str, day: &str, hour: &str, book: bool) -> Result<()> {
        let mut c = self.campaign(campaign).await?;
        let log_list_id = self.wanted_list().await?;
        let (days, hours) = (day_or_all(day)?, hours(hour)?);
        let count = self.cli.options.int("count", 1);
        for &day_of_week in &days {
            for &hour in &hours {
                c.slots
                    .retain(|s| (s.log_list_id, s.day_of_week, s.hour) != (log_list_id, day_of_week, hour));
                if book {
                    c.slots.push(AdCampaignSlotDto {
                        day_of_week,
                        hour,
                        log_list_id,
                        count,
                    });
                }
            }
        }
        let saved = self.scheduling.save_campaign(&c).await?;
        let (cells, verb) = (days.len() * hours.len(), if book { "reservee(s)" } else { "liberee(s)" });
        let weekly = saved.weekly_bookings();
        tracing::info!(
            "Campagne {} : {cells} case(s) {verb} (liste {log_list_id}) -> {weekly} passage(s)/semaine",
            saved.name
        );
        Ok(())
    }

    pub(super) async fn remove_campaign(&self, campaign: &str) -> Result<()> {
        let c = self.campaign(campaign).await?;
        let deleted = self.scheduling.delete_campaign(self.station.id, c.id).await?;
        tracing::info!("Campagne {} : {}", c.name, if deleted { "supprimee" } else { "introuvable" });
        Ok(())
    }

    /// `--from`, `--to` : sinon la periode de la campagne.
    pub(super) async fn report_campaign(&self, campaign: &str) -> Result<()> {
        let c = self.campaign(campaign).await?;
        let from = self.cli.options.get("from").map(date).transpose()?.unwrap_or(c.start_date);
        let to = self.cli.options.get("to").map(date).transpose()?.unwrap_or(c.end_date);
        let (start, end) = (station_midnight(from, 0, self.zone)?, station_midnight(to, 1, self.zone)?);
        let r = self.scheduling.campaign_report(self.station.id, c.id, start, end).await?;
        let spot = format!("#{} {}", r.media_item_id, r.media_title);
        let (id, booked, played) = (r.campaign_id, r.booked, r.played);
        say!(
            "Campagne {} (#{id}) spot {spot} : {booked} passage(s) reserve(s), {played} diffuse(s) du {from} au {to}",
            r.name
        );
        for play in &r.plays {
            let at = zoned(play.started_at_utc, self.zone, "%Y-%m-%d %H:%M:%S");
            let note = play.note.as_ref().map(|note| format!("  {note}")).unwrap_or_default();
            say!("  {at}  {}  {}{note}", mm_ss(play.played_ms.into()), play.source);
        }
        Ok(())
    }

    /// « Nom;Annonceur;spot(id);debut;fin;priorite;liste;jours(lun,mar|all);heures(6-9,12|all)[;count] ».
    pub(super) async fn import_campaigns(&self, file: &str) -> Result<()> {
        let id = self.station.id;
        let lists = self.scheduling.lists(id).await?;
        let known = self.scheduling.campaigns(id, true).await?;
        let mut campaigns: Vec<AdCampaignDto> = Vec::new();
        for (line_number, line) in import_lines(file)? {
            let f: Vec<&str> = line.split(';').map(str::trim).collect();
            let &[name, advertiser, spot, from, to, priority, list, day, hour, ref rest @ ..] = &f[..] else {
                let expected = "9 champs attendus (Nom;Annonceur;spot;debut;fin;priorite;liste;jours;heures[;count])";
                return Err(HostError::argument(format!("Ligne {line_number} : {expected}")));
            };
            let index = match campaigns.iter().position(|c| eq_ignore_case(&c.name, name)) {
                Some(index) => index,
                None => {
                    campaigns.push(AdCampaignDto {
                        id: known.iter().find(|c| eq_ignore_case(&c.name, name)).map_or(0, |c| c.id),
                        station_id: id,
                        name: name.to_owned(),
                        advertiser: Some(advertiser.to_owned()).filter(|name| !name.is_empty()),
                        media_item_id: number(spot)?,
                        start_date: date(from)?,
                        end_date: date(to)?,
                        priority: number(priority)?,
                        is_active: true,
                        notes: Some("Import mAirList".to_owned()),
                        ..Default::default()
                    });
                    campaigns.len() - 1
                }
            };
            let log_list_id = match format::wanted_list(Some(list)) {
                Some(code) => {
                    let found = lists.iter().find(|list| eq_ignore_case(&list.code, code));
                    found
                        .ok_or_else(|| HostError::argument(format!("Ligne {line_number} : liste {code} inconnue")))?
                        .id
                }
                None => 0,
            };
            let count = rest.first().and_then(|count| parse_int(count)).unwrap_or(1);
            let hours = hours(hour)?;
            for day_of_week in days(day)? {
                campaigns[index].slots.extend(hours.iter().map(|&hour| AdCampaignSlotDto {
                    day_of_week,
                    hour,
                    log_list_id,
                    count,
                }));
            }
        }
        if campaigns.is_empty() {
            return Err(HostError::argument("Aucune campagne dans le fichier"));
        }
        for campaign in &campaigns {
            let c = self.scheduling.save_campaign(campaign).await?;
            let (from, to) = (log_date(c.start_date), log_date(c.end_date));
            tracing::info!(
                "Campagne {} (#{}) : {} passage(s)/semaine, {from} -> {to}",
                c.name,
                c.id,
                c.weekly_bookings()
            );
        }
        Ok(())
    }

    /// Par numero, sinon par nom.
    async fn campaign(&self, wanted: &str) -> Result<AdCampaignDto> {
        let mut all = self.scheduling.campaigns(self.station.id, true).await?;
        let by_id = parse_int(wanted).and_then(|id| all.iter().position(|c| c.id == id));
        let found = by_id.or_else(|| all.iter().position(|c| eq_ignore_case(&c.name, wanted)));
        let found = found.ok_or_else(|| HostError::argument(format!("Campagne « {wanted} » inconnue (program campaigns <station>)")))?;
        Ok(all.swap_remove(found))
    }
}

/// `lun 6h,7hx2`.
fn describe_day(day: i32, slots: &[&AdCampaignSlotDto]) -> String {
    let mut slots: Vec<_> = slots.iter().filter(|slot| slot.day_of_week == day).collect();
    slots.sort_by_key(|slot| slot.hour);
    let count = |count: i32| if count > 1 { format!("x{count}") } else { String::new() };
    let hours: Vec<_> = slots.iter().map(|slot| format!("{}h{}", slot.hour, count(slot.count))).collect();
    format!("{} {}", day_label(day), hours.join(","))
}

/// Les valeurs, chacune une fois, dans l'ordre ou elles viennent.
fn distinct(values: impl Iterator<Item = i32>) -> Vec<i32> {
    let mut seen = Vec::new();
    for value in values {
        if !seen.contains(&value) {
            seen.push(value);
        }
    }
    seen
}
