//! `event`, `binding`, `actionlist` : evenements horodates et liaisons declencheur -> actions (jalon 7). Les actions s'ecrivent en texte :
//! `InsertMedia id=12 position=Top timing=Hard; PlayNext; SetMode mode=Auto`.

use radio_automation::actions::{ActionList, EventSchedule};
use radio_contracts::text::eq_ignore_case;
use radio_contracts::{ActionListDto, DateTime, DateTimeKind, EventDto, ScheduleKind, TimeZone, TriggerBindingDto, TriggerKind};
use radio_server_core::actions::EventService;
use radio_server_core::grid_time::find_time_zone;
use radio_server_data::Station;

use super::format::{date, date_time, full_path, number, read_text, time, user_name, zoned};
use super::{Cli, unknown};
use crate::error::{HostError, Result};

const ALL_DAYS: i32 = 0x7F;
const DAY_AND_TIME: &str = "%a %d/%m %H:%M:%S";

struct Events<'a> {
    cli: &'a Cli<'a>,
    service: EventService,
    station: Station,
    zone: TimeZone,
}

pub async fn run(cli: &Cli<'_>, family: &str, command: &str, station: &str, args: &[&str]) -> Result<u8> {
    let station = cli.station(station).await?;
    let zone = find_time_zone(Some(&station.time_zone));
    let events = Events {
        cli,
        service: EventService::new(cli.db()?),
        station,
        zone,
    };
    match (family, command, args) {
        ("event", "list", _) => events.list().await?,
        ("event", "add", [name, ..]) => events.add(name).await?,
        ("event", "remove", [name, ..]) => {
            let deleted = events.service.delete_event(events.station.id, name).await?;
            tracing::info!("Evenement {name} {}", if deleted { "supprime" } else { "inconnu" });
        }
        ("event", "test", [name, ..]) => events.test(name).await?,
        ("event", "export", [file, ..]) => {
            let xml = events.service.export_xml(events.station.id).await?;
            std::fs::write(file, xml)?;
            tracing::info!("Export ecrit : {}", full_path(file));
        }
        ("event", "import", [file, ..]) => events.import(file).await?,
        ("binding", "list", _) => events.list_bindings().await?,
        ("binding", "add", [kind, key, ..]) => events.add_binding(kind, key).await?,
        ("binding", "remove", [id, ..]) => {
            let deleted = events.service.delete_binding(events.station.id, number(id)?).await?;
            tracing::info!("Liaison {}", if deleted { "supprimee" } else { "inconnue" });
        }
        ("actionlist", "list", _) => events.list_action_lists().await?,
        ("actionlist", "add", [name, ..]) => {
            let list = ActionListDto {
                id: 0,
                station_id: events.station.id,
                name: (*name).to_owned(),
                xml: events.actions()?,
            };
            let saved = events.service.save_list(&list).await?;
            tracing::info!("Liste {} enregistree (id {})", saved.name, saved.id);
        }
        ("actionlist", "remove", [name, ..]) => {
            let deleted = events.service.delete_list(events.station.id, name).await?;
            tracing::info!("Liste {name} {}", if deleted { "supprimee" } else { "inconnue" });
        }
        _ => return Ok(unknown()),
    }
    Ok(0)
}

impl Events<'_> {
    /// `--actions`, en XML.
    fn actions(&self) -> Result<String> {
        let text = self
            .cli
            .options
            .get("actions")
            .ok_or_else(|| HostError::argument("--actions \"...\" obligatoire"))?;
        Ok(ActionList::parse_text(text, None)?.to_xml()?)
    }

    async fn list(&self) -> Result<()> {
        let events = self.service.get_events(self.station.id).await?;
        if events.is_empty() {
            say!("Aucun evenement.");
        }
        for e in events {
            let (off, schedule, actions) = (
                mark(e.is_enabled),
                EventSchedule::from(e.schedule).describe()?,
                text(&e.actions_xml)?,
            );
            let next = self.moment(e.next_utc, DAY_AND_TIME);
            let last = self.moment(e.last_fired_utc, "%d/%m %H:%M");
            say!(
                "{:>4} {off} {:<24} {schedule:<60} prochain {next:<22} dernier {last:<12} {actions}",
                e.id,
                e.name
            );
        }
        Ok(())
    }

    fn moment(&self, utc: Option<DateTime>, format: &str) -> String {
        utc.map_or_else(|| "—".to_owned(), |utc| zoned(utc, self.zone, format))
    }

    async fn add(&self, name: &str) -> Result<()> {
        let options = self.cli.options;
        let mut schedule = self.schedule()?;
        schedule.from_date = options.get("from").map(date).transpose()?;
        schedule.to_date = options.get("to").map(date).transpose()?;
        let event = EventDto {
            station_id: self.station.id,
            name: name.to_owned(),
            is_enabled: !options.has("disabled"),
            schedule: schedule.to_dto(),
            actions_xml: self.actions()?,
            ..Default::default()
        };
        let saved = self.service.save_event(&event, Some(&user_name())).await?;
        let next = self.moment(saved.next_utc, DAY_AND_TIME);
        tracing::info!(
            "Evenement {} enregistre (id {}) : {} ; prochain {next}",
            saved.name,
            saved.id,
            schedule.describe()?
        );
        Ok(())
    }

    fn schedule(&self) -> Result<EventSchedule> {
        let options = self.cli.options;
        let lead_seconds = options.int("lead", 0);
        if let Some(once) = options.get("once") {
            return Ok(EventSchedule::once(
                DateTime::new(date_time(once)?, DateTimeKind::Unspecified),
                lead_seconds,
            ));
        }
        let days_mask = EventSchedule::parse_days_mask(options.get("days"))?;
        let kind = if days_mask == ALL_DAYS {
            ScheduleKind::Daily
        } else {
            ScheduleKind::Weekly
        };
        let schedule = EventSchedule {
            days_mask,
            lead_seconds,
            ..EventSchedule::new(kind)
        };
        if let Some(at) = options.get("at") {
            use chrono::Timelike;
            let not_a_time = || {
                HostError::Other(
                    "System.FormatException",
                    format!("String '{at}' was not recognized as a valid TimeOnly."),
                )
            };
            let at = time(at).ok_or_else(not_a_time)?;
            return Ok(EventSchedule {
                hours_mask: 1 << at.hour(),
                minutes: at.minute().to_string(),
                second: at.second() as i32,
                ..schedule
            });
        }
        if let Some(minutes) = options.get("hourly") {
            return Ok(EventSchedule {
                hours_mask: EventSchedule::parse_hours_mask(options.get("hours"))?,
                minutes: minutes.to_owned(),
                second: options.int("second", 0),
                ..schedule
            });
        }
        Err(HostError::argument(
            "Planification : --at HH:mm[:ss] | --hourly 0,20,40 [--hours 6-9] | --once yyyy-MM-ddTHH:mm",
        ))
    }

    /// Prochains passages, sans rien declencher.
    async fn test(&self, name: &str) -> Result<()> {
        let events = self.service.get_events(self.station.id).await?;
        let event = events.into_iter().find(|event| eq_ignore_case(&event.name, name));
        let event = event.ok_or_else(|| HostError::argument(format!("Evenement inconnu : {name}")))?;
        let schedule = EventSchedule::from(event.schedule);
        say!("{} : {}", event.name, schedule.describe()?);
        say!("Actions : {}", text(&event.actions_xml)?);
        let mut after = DateTime::utc_now();
        for _ in 0..self.cli.options.int("count", 5) {
            let Some(next) = schedule.next_nominal_utc(after, self.zone)? else {
                say!("  (plus d'occurrence)");
                break;
            };
            let fired = zoned(schedule.fire_time_utc(next), self.zone, "%H:%M:%S");
            say!("  {}  (actions a {fired})", zoned(next, self.zone, "%a %d/%m/%Y %H:%M:%S"));
            after = next;
        }
        Ok(())
    }

    /// `--replace` : les definitions en place disparaissent.
    async fn import(&self, file: &str) -> Result<()> {
        let replace = self.cli.options.has("replace");
        let i = self.service.import_xml(self.station.id, &read_text(file)?, replace).await?;
        let replaced = if replace { " (definitions precedentes remplacees)" } else { "" };
        tracing::info!(
            "Import : {} evenement(s), {} liaison(s), {} liste(s){replaced}",
            i.events,
            i.bindings,
            i.lists
        );
        Ok(())
    }

    async fn list_bindings(&self) -> Result<()> {
        let bindings = self.service.get_bindings(self.station.id).await?;
        if bindings.is_empty() {
            say!("Aucune liaison.");
        }
        for b in bindings {
            let (off, name, actions) = (mark(b.is_enabled), b.name.as_deref().unwrap_or_default(), text(&b.actions_xml)?);
            say!("{:>4} {off} {:<12} {:<20} {name:<20} {actions}", b.id, b.kind, b.key);
        }
        Ok(())
    }

    async fn add_binding(&self, kind: &str, key: &str) -> Result<()> {
        let kind = TriggerKind::parse(kind).ok_or_else(|| HostError::argument(format!("Requested value '{kind}' was not found.")))?;
        let binding = TriggerBindingDto {
            id: 0,
            station_id: self.station.id,
            kind,
            key: key.to_owned(),
            name: self.cli.options.owned("name"),
            is_enabled: !self.cli.options.has("disabled"),
            actions_xml: self.actions()?,
        };
        let saved = self.service.save_binding(&binding).await?;
        tracing::info!("Liaison {}:{} enregistree (id {})", saved.kind, saved.key, saved.id);
        Ok(())
    }

    async fn list_action_lists(&self) -> Result<()> {
        let lists = self.service.get_lists(self.station.id).await?;
        if lists.is_empty() {
            say!("Aucune liste.");
        }
        for list in lists {
            say!("{:>4} {:<24} {}", list.id, list.name, text(&list.xml)?);
        }
        Ok(())
    }
}

fn mark(enabled: bool) -> &'static str {
    if enabled { " " } else { "x" }
}

fn text(actions_xml: &str) -> Result<String> {
    Ok(ActionList::from_xml(actions_xml)?.to_text())
}
