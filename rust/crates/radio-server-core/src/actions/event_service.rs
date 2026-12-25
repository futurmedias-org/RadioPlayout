//! Porte de `Actions/EventService.cs`.

use std::fmt::Write;

use chrono::NaiveDate;
use radio_automation::actions::{ActionList, EventSchedule, ScheduledEvent, TriggerBinding};
use radio_contracts::text::is_blank;
use radio_contracts::{ActionListDto, ArgumentError, DateTime, EventDto, ScheduleKind, TimeZone, TriggerBindingDto, TriggerKind};
use radio_server_data::{ActionListRow, DbError, EventRow, RadioDb, RadioDbContext, Station, TriggerBindingRow, list, params, transaction};
use roxmltree::{Document, Node, ParsingOptions};

use crate::error::{CoreError, Result};
use crate::grid_time::find_time_zone;
use crate::support::xml_attribute;

/// Definitions chargees pour le moteur d'une station.
#[derive(Debug, Clone)]
pub struct StationActionDefinitions {
    pub time_zone: TimeZone,
    pub events: Vec<ScheduledEvent>,
    pub bindings: Vec<TriggerBinding>,
    pub lists: Vec<ActionList>,
}

/// Nombre de definitions lues dans un export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportedDefinitions {
    pub events: usize,
    pub bindings: usize,
    pub lists: usize,
}

/// Referentiel des evenements, liaisons et listes d'actions d'une station : ecriture validee (XML et planification verifies avant), chargement pour le moteur,
/// import et export XML complets.
#[derive(Clone)]
pub struct EventService {
    db: RadioDb,
}

const EXPORT_VERSION: i32 = 1;

impl EventService {
    pub const EXPORT_ROOT: &'static str = "RadioEvents";

    pub fn new(db: &RadioDb) -> Self {
        EventService { db: db.clone() }
    }

    // ------------------------------------------------------------------
    // Evenements
    // ------------------------------------------------------------------

    /// Enregistre un evenement, retrouve par son identifiant, sinon par son nom.
    pub async fn save_event(&self, dto: &EventDto, updated_by: Option<&str>) -> Result<EventDto> {
        let actions_xml = normalized(&dto.actions_xml, &dto.name)?;
        let schedule = EventSchedule::from(dto.schedule.clone());
        schedule.minute_list().map_err(unreadable)?;
        if schedule.kind == ScheduleKind::Once && schedule.once_local.is_none() {
            return Err(CoreError::argument("Un événement unique doit avoir une date et une heure."));
        }
        let mut db = self.db.context();
        let mine = db
            .query::<EventRow>()
            .filter("`StationId` = ?", params![dto.station_id])
            .filter_if(dto.id > 0, "`Id` = ?", params![dto.id])
            .filter_if(dto.id <= 0, "`Name` = ?", params![dto.name.as_str()]);
        let fill = |row: &mut EventRow| {
            row.name.clone_from(&dto.name);
            row.is_enabled = dto.is_enabled;
            row.schedule_kind = schedule.kind.value();
            row.once_local = schedule.once_local;
            row.days_mask = schedule.days_mask;
            row.hours_mask = schedule.hours_mask;
            row.minutes.clone_from(&schedule.minutes);
            row.second = schedule.second;
            row.from_date = schedule.from_date;
            row.to_date = schedule.to_date;
            row.lead_seconds = schedule.lead_seconds;
            row.actions_xml.clone_from(&actions_xml);
            row.updated_at_utc = DateTime::utc_now();
            row.updated_by = updated_by.map(str::to_owned);
        };
        let row = match mine.tracked_first().await? {
            Some(mut row) => {
                fill(&mut row);
                db.update(&mut row).await?;
                row.into_inner()
            }
            None => {
                let mut row = EventRow {
                    station_id: dto.station_id,
                    ..Default::default()
                };
                fill(&mut row);
                db.add(&mut row).await?;
                row
            }
        };
        let zone = time_zone(&mut db, dto.station_id).await?;
        Self::event_dto(&row, zone)
    }

    pub async fn get_events(&self, station_id: i32) -> Result<Vec<EventDto>> {
        let mut db = self.db.context();
        let zone = time_zone(&mut db, station_id).await?;
        let rows = db
            .query::<EventRow>()
            .filter("`StationId` = ?", params![station_id])
            .order_by("`Name`");
        rows.to_list().await?.iter().map(|r| Self::event_dto(r, zone)).collect()
    }

    pub async fn delete_event(&self, station_id: i32, name: &str) -> Result<bool> {
        let mut db = self.db.context();
        let row = db
            .query::<EventRow>()
            .filter("`StationId` = ? AND `Name` = ?", params![station_id, name]);
        let Some(row) = row.first().await? else { return Ok(false) };
        db.remove(&row).await?;
        Ok(true)
    }

    /// Note l'heure nominale du dernier tir. Une panne va au journal : l'antenne n'en depend pas.
    pub async fn mark_fired(&self, event_id: i64, nominal_utc: DateTime) {
        let mut db = self.db.context();
        let event = db.query::<EventRow>().filter("`Id` = ?", params![event_id]);
        if let Err(error) = event.update("`LastFiredUtc` = ?", params![nominal_utc]).await {
            tracing::warn!("LastFired non enregistre pour l'evenement {event_id} : {error}");
        }
    }

    // ------------------------------------------------------------------
    // Liaisons et listes
    // ------------------------------------------------------------------

    pub async fn save_binding(&self, dto: &TriggerBindingDto) -> Result<TriggerBindingDto> {
        let actions_xml = normalized(&dto.actions_xml, dto.name.as_deref().unwrap_or(&dto.key))?;
        if is_blank(Some(&dto.key)) {
            return Err(CoreError::argument("Clé de déclencheur obligatoire (« * » = toutes)."));
        }
        let mut db = self.db.context();
        let mine = db
            .query::<TriggerBindingRow>()
            .filter("`StationId` = ?", params![dto.station_id])
            .filter_if(dto.id > 0, "`Id` = ?", params![dto.id])
            .filter_if(dto.id <= 0, "`Kind` = ? AND `Key` = ?", params![dto.kind.value(), dto.key.as_str()])
            .filter_if(dto.id <= 0 && dto.name.is_none(), "`Name` IS NULL", params![])
            .filter_if(dto.id <= 0 && dto.name.is_some(), "`Name` = ?", params![dto.name.as_deref()]);
        let fill = |row: &mut TriggerBindingRow| {
            row.kind = dto.kind.value();
            row.key.clone_from(&dto.key);
            row.name.clone_from(&dto.name);
            row.is_enabled = dto.is_enabled;
            row.actions_xml.clone_from(&actions_xml);
            row.updated_at_utc = DateTime::utc_now();
        };
        if let Some(mut row) = mine.tracked_first().await? {
            fill(&mut row);
            db.update(&mut row).await?;
            return Ok(Self::binding_dto(&row));
        }
        let mut row = TriggerBindingRow {
            station_id: dto.station_id,
            ..Default::default()
        };
        fill(&mut row);
        db.add(&mut row).await?;
        Ok(Self::binding_dto(&row))
    }

    pub async fn get_bindings(&self, station_id: i32) -> Result<Vec<TriggerBindingDto>> {
        let mut db = self.db.context();
        let rows = db
            .query::<TriggerBindingRow>()
            .filter("`StationId` = ?", params![station_id])
            .order_by("`Kind`, `Key`");
        Ok(rows.to_list().await?.iter().map(Self::binding_dto).collect())
    }

    pub async fn delete_binding(&self, station_id: i32, id: i64) -> Result<bool> {
        let mut db = self.db.context();
        let row = db
            .query::<TriggerBindingRow>()
            .filter("`Id` = ? AND `StationId` = ?", params![id, station_id]);
        let Some(row) = row.first().await? else { return Ok(false) };
        db.remove(&row).await?;
        Ok(true)
    }

    pub async fn save_list(&self, dto: &ActionListDto) -> Result<ActionListDto> {
        if is_blank(Some(&dto.name)) {
            return Err(CoreError::argument("Nom de liste obligatoire."));
        }
        let mut actions = parsed(&dto.xml, &dto.name)?;
        actions.name = Some(dto.name.clone());
        let xml = actions.to_xml()?;
        let mut db = self.db.context();
        let mine = db
            .query::<ActionListRow>()
            .filter("`StationId` = ? AND `Name` = ?", params![dto.station_id, dto.name.as_str()]);
        if let Some(mut row) = mine.tracked_first().await? {
            row.xml = xml;
            row.updated_at_utc = DateTime::utc_now();
            db.update(&mut row).await?;
            return Ok(list_dto(&row));
        }
        let mut row = ActionListRow {
            station_id: dto.station_id,
            name: dto.name.clone(),
            xml,
            ..Default::default()
        };
        db.add(&mut row).await?;
        Ok(list_dto(&row))
    }

    pub async fn get_lists(&self, station_id: i32) -> Result<Vec<ActionListDto>> {
        let mut db = self.db.context();
        let rows = db
            .query::<ActionListRow>()
            .filter("`StationId` = ?", params![station_id])
            .order_by("`Name`");
        Ok(rows.to_list().await?.iter().map(list_dto).collect())
    }

    pub async fn delete_list(&self, station_id: i32, name: &str) -> Result<bool> {
        let mut db = self.db.context();
        let row = db
            .query::<ActionListRow>()
            .filter("`StationId` = ? AND `Name` = ?", params![station_id, name]);
        let Some(row) = row.first().await? else { return Ok(false) };
        db.remove(&row).await?;
        Ok(true)
    }

    // ------------------------------------------------------------------
    // Chargement pour le moteur
    // ------------------------------------------------------------------

    pub async fn load_definitions(&self, station_id: i32) -> Result<StationActionDefinitions> {
        let mut db = self.db.context();
        let time_zone = time_zone(&mut db, station_id).await?;
        let of_station = || params![station_id];
        let events = db.query::<EventRow>().filter("`StationId` = ?", of_station()).to_list().await?;
        let bindings = db
            .query::<TriggerBindingRow>()
            .filter("`StationId` = ?", of_station())
            .to_list()
            .await?;
        let lists = db
            .query::<ActionListRow>()
            .filter("`StationId` = ?", of_station())
            .to_list()
            .await?;
        let named = |row: ActionListRow| {
            ActionList::from_xml(&row.xml).map(|actions| ActionList {
                name: Some(row.name),
                ..actions
            })
        };
        Ok(StationActionDefinitions {
            time_zone,
            events: events.iter().map(Self::to_event).collect::<Result<_>>()?,
            bindings: bindings.iter().map(Self::to_binding).collect::<Result<_>>()?,
            lists: lists.into_iter().map(named).collect::<std::result::Result<_, _>>()?,
        })
    }

    // ------------------------------------------------------------------
    // Import / export XML
    // ------------------------------------------------------------------

    pub async fn export_xml(&self, station_id: i32) -> Result<String> {
        let mut db = self.db.context();
        let station = db.query::<Station>().filter("`Id` = ?", params![station_id]).first().await?;
        let station = station.ok_or_else(|| CoreError::argument(format!("Station #{station_id} inconnue")))?;
        let of_station = || params![station_id];
        let events = db
            .query::<EventRow>()
            .filter("`StationId` = ?", of_station())
            .order_by("`Name`")
            .to_list()
            .await?;
        let bindings = db
            .query::<TriggerBindingRow>()
            .filter("`StationId` = ?", of_station())
            .order_by("`Kind`, `Key`")
            .to_list()
            .await?;
        let lists = db
            .query::<ActionListRow>()
            .filter("`StationId` = ?", of_station())
            .order_by("`Name`")
            .to_list()
            .await?;

        let mut children = String::new();
        for e in &events {
            let mut tag = Tag::new("Event");
            tag.text("name", &e.name)?;
            tag.text("enabled", if e.is_enabled { "true" } else { "false" })?;
            tag.text("kind", &ScheduleKind::from_value(e.schedule_kind).to_string())?;
            tag.some("once", e.once_local.map(|once| once.naive().format("%Y-%m-%dT%H:%M:%S")))?;
            tag.some("days", Some(e.days_mask).filter(|m| *m != 0))?;
            tag.some("hours", Some(e.hours_mask).filter(|m| *m != 0))?;
            tag.text("minutes", &e.minutes)?;
            tag.some("second", Some(e.second).filter(|s| *s != 0))?;
            tag.some("from", e.from_date)?;
            tag.some("to", e.to_date)?;
            tag.some("lead", Some(e.lead_seconds).filter(|l| *l != 0))?;
            tag.close(&mut children, &ActionList::from_xml(&e.actions_xml)?)?;
        }
        for b in &bindings {
            let mut tag = Tag::new("Binding");
            tag.text("kind", &TriggerKind::from_value(b.kind).to_string())?;
            tag.text("key", &b.key)?;
            tag.text("enabled", if b.is_enabled { "true" } else { "false" })?;
            tag.some("name", b.name.as_ref().filter(|n| !n.is_empty()))?;
            tag.close(&mut children, &ActionList::from_xml(&b.actions_xml)?)?;
        }
        for l in &lists {
            let mut tag = Tag::new("List");
            tag.text("name", &l.name)?;
            let mut actions = ActionList::from_xml(&l.xml)?;
            actions.name = Some(l.name.clone());
            tag.close(&mut children, &actions)?;
        }

        let name = Self::EXPORT_ROOT;
        let mut root = Tag::new(name);
        root.some("version", Some(EXPORT_VERSION))?;
        root.text("station", &station.code)?;
        root.some("exportedUtc", Some(DateTime::utc_now().naive().format("%Y-%m-%d %H:%M:%SZ")))?;
        Ok(match children.is_empty() {
            true => format!("{} />", root.0),
            false => format!("{}>{children}{LINE}</{name}>", root.0),
        })
    }

    /// Importe un export complet, tout ou rien. `replace` : les definitions de la station sont supprimees d'abord ; sinon les evenements et les listes de meme nom
    /// sont remplaces, et les liaisons ajoutees.
    pub async fn import_xml(&self, station_id: i32, xml: &str, replace: bool) -> Result<ImportedDefinitions> {
        let import = Import::read(station_id, xml)?;
        let mut db = self.db.context();
        transaction!(db, {
            let mut import = import.clone(); // une transaction rejouee repart de lignes neuves
            let names = list(import.events.iter().map(|e| e.name.as_str()));
            db.query::<EventRow>()
                .filter("`StationId` = ?", params![station_id])
                .filter_if(!replace, "`Name` IN ?", params![names])
                .delete()
                .await?;
            let names = list(import.lists.iter().map(|l| l.name.as_str()));
            db.query::<ActionListRow>()
                .filter("`StationId` = ?", params![station_id])
                .filter_if(!replace, "`Name` IN ?", params![names])
                .delete()
                .await?;
            if replace {
                db.query::<TriggerBindingRow>()
                    .filter("`StationId` = ?", params![station_id])
                    .delete()
                    .await?;
            }
            let mut save = db.save();
            save.add_range(&mut import.events)
                .add_range(&mut import.bindings)
                .add_range(&mut import.lists);
            save.commit().await?;
            Ok::<_, DbError>(())
        })?;
        Ok(ImportedDefinitions {
            events: import.events.len(),
            bindings: import.bindings.len(),
            lists: import.lists.len(),
        })
    }

    // ------------------------------------------------------------------
    // Lignes de la base vers le moteur et le contrat
    // ------------------------------------------------------------------

    pub fn to_event(r: &EventRow) -> Result<ScheduledEvent> {
        Ok(ScheduledEvent {
            id: r.id,
            name: r.name.clone(),
            is_enabled: r.is_enabled,
            schedule: schedule(r),
            actions: named_or(&r.actions_xml, &r.name)?,
        })
    }

    pub fn to_binding(r: &TriggerBindingRow) -> Result<TriggerBinding> {
        Ok(TriggerBinding {
            id: r.id,
            kind: TriggerKind::from_value(r.kind),
            key: r.key.clone(),
            name: r.name.clone(),
            is_enabled: r.is_enabled,
            actions: named_or(&r.actions_xml, r.name.as_deref().unwrap_or(&r.key))?,
        })
    }

    pub fn event_dto(r: &EventRow, zone: TimeZone) -> Result<EventDto> {
        let schedule = schedule(r);
        let next_utc = match r.is_enabled {
            true => schedule.next_nominal_utc(DateTime::utc_now(), zone)?,
            false => None,
        };
        Ok(EventDto {
            id: r.id,
            station_id: r.station_id,
            name: r.name.clone(),
            is_enabled: r.is_enabled,
            schedule: schedule.to_dto(),
            actions_xml: r.actions_xml.clone(),
            last_fired_utc: r.last_fired_utc,
            next_utc,
        })
    }

    pub fn binding_dto(r: &TriggerBindingRow) -> TriggerBindingDto {
        TriggerBindingDto {
            id: r.id,
            station_id: r.station_id,
            kind: TriggerKind::from_value(r.kind),
            key: r.key.clone(),
            name: r.name.clone(),
            is_enabled: r.is_enabled,
            actions_xml: r.actions_xml.clone(),
        }
    }
}

fn list_dto(r: &ActionListRow) -> ActionListDto {
    ActionListDto {
        id: r.id,
        station_id: r.station_id,
        name: r.name.clone(),
        xml: r.xml.clone(),
    }
}

fn schedule(r: &EventRow) -> EventSchedule {
    EventSchedule {
        kind: ScheduleKind::from_value(r.schedule_kind),
        once_local: r.once_local,
        days_mask: r.days_mask,
        hours_mask: r.hours_mask,
        minutes: r.minutes.clone(),
        second: r.second,
        from_date: r.from_date,
        to_date: r.to_date,
        lead_seconds: r.lead_seconds,
    }
}

fn named_or(xml: &str, name: &str) -> Result<ActionList> {
    let mut actions = ActionList::from_xml(xml)?;
    actions.name.get_or_insert_with(|| name.to_owned());
    Ok(actions)
}

fn unreadable(error: ArgumentError) -> CoreError {
    CoreError::Format(error.0)
}

fn parsed(xml: &str, what: &str) -> Result<ActionList> {
    ActionList::from_xml(xml).map_err(|e| CoreError::argument(format!("Actions de « {what} » invalides : {e}")))
}

/// Le XML tel qu'il est garde en base : relu puis reecrit.
fn normalized(xml: &str, what: &str) -> Result<String> {
    Ok(parsed(xml, what)?.to_xml()?)
}

async fn time_zone(db: &mut RadioDbContext, station_id: i32) -> std::result::Result<TimeZone, DbError> {
    let station = db.query::<Station>().filter("`Id` = ?", params![station_id]);
    let name = station.column::<Option<String>>("`TimeZone`").await?.flatten();
    Ok(find_time_zone(name.as_deref()))
}

// ------------------------------------------------------------------
// Export
// ------------------------------------------------------------------

const LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// Une balise ouvrante en cours d'ecriture.
struct Tag(String, &'static str);

impl Tag {
    fn new(name: &'static str) -> Self {
        Tag(format!("<{name}"), name)
    }

    fn text(&mut self, name: &str, value: &str) -> std::result::Result<(), ArgumentError> {
        xml_attribute(&mut self.0, name, value)
    }

    fn some(&mut self, name: &str, value: Option<impl ToString>) -> std::result::Result<(), ArgumentError> {
        value.map_or(Ok(()), |v| self.text(name, &v.to_string()))
    }

    /// Ecrit l'element dans la racine, avec sa liste d'actions pour seul enfant.
    fn close(self, out: &mut String, actions: &ActionList) -> std::result::Result<(), ArgumentError> {
        let Tag(open, name) = self;
        // Une fin de ligne dans un attribut est ecrite en entite : celles du texte sont toutes des retraits.
        let actions = actions.to_xml()?.replace('\n', "\n    ");
        _ = write!(out, "{LINE}  {open}>{LINE}    {actions}{LINE}  </{name}>");
        Ok(())
    }
}

// ------------------------------------------------------------------
// Import
// ------------------------------------------------------------------

#[derive(Clone, Default)]
struct Import {
    events: Vec<EventRow>,
    bindings: Vec<TriggerBindingRow>,
    lists: Vec<ActionListRow>,
}

impl Import {
    fn read(station_id: i32, xml: &str) -> Result<Self> {
        let options = ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        };
        let document = Document::parse_with_options(xml, options).map_err(|e| CoreError::Format(e.to_string()))?;
        let root = document.root_element();
        if root.tag_name().name() != EventService::EXPORT_ROOT {
            return Err(CoreError::Format(format!("Racine attendue : {}", EventService::EXPORT_ROOT)));
        }
        let version = number(root, "version")?.unwrap_or(EXPORT_VERSION);
        if version > EXPORT_VERSION {
            return Err(CoreError::Format(format!("Version d'export {version} non prise en charge")));
        }

        let mut import = Import::default();
        for element in root.children().filter(Node::is_element) {
            let tag = element.tag_name().name();
            let actions = element.children().find(|c| c.has_tag_name("ActionList"));
            let actions = actions.ok_or_else(|| CoreError::Format(format!("{tag} sans ActionList")))?;
            let actions_xml = ActionList::from_xml(&xml[actions.range()]).map_err(unreadable)?.to_xml()?;
            let text = |name: &str| element.attribute(name).map(str::to_owned);
            let is_enabled = element.attribute("enabled").is_none_or(|e| e == "true");
            let missing = |what: &str| CoreError::Format(what.to_owned());
            match tag {
                "Event" => import.events.push(EventRow {
                    station_id,
                    name: text("name").ok_or_else(|| missing("Event sans nom"))?,
                    is_enabled,
                    schedule_kind: match element.attribute("kind") {
                        Some(kind) => ScheduleKind::parse(kind.trim()).ok_or_else(|| unknown(kind))?.value(),
                        None => ScheduleKind::Daily.value(),
                    },
                    once_local: element
                        .attribute("once")
                        .map(|t| DateTime::parse(t).ok_or_else(|| bad_date(t)))
                        .transpose()?,
                    days_mask: number(element, "days")?.unwrap_or(0),
                    hours_mask: number(element, "hours")?.unwrap_or(0),
                    minutes: text("minutes").unwrap_or_else(|| "0".to_owned()),
                    second: number(element, "second")?.unwrap_or(0),
                    from_date: date(element, "from")?,
                    to_date: date(element, "to")?,
                    lead_seconds: number(element, "lead")?.unwrap_or(0),
                    actions_xml,
                    updated_by: Some("import".to_owned()),
                    ..Default::default()
                }),
                "Binding" => {
                    let kind = element.attribute("kind").ok_or_else(|| missing("Binding sans kind"))?;
                    import.bindings.push(TriggerBindingRow {
                        station_id,
                        kind: TriggerKind::parse(kind.trim()).ok_or_else(|| unknown(kind))?.value(),
                        key: text("key").unwrap_or_else(|| "*".to_owned()),
                        name: text("name"),
                        is_enabled,
                        actions_xml,
                        ..Default::default()
                    });
                }
                "List" => import.lists.push(ActionListRow {
                    station_id,
                    name: text("name").ok_or_else(|| missing("List sans nom"))?,
                    xml: actions_xml,
                    ..Default::default()
                }),
                other => return Err(CoreError::Format(format!("Élément inconnu dans l'export : {other}"))),
            }
        }
        for event in &import.events {
            schedule(event).minute_list().map_err(unreadable)?;
        }
        Ok(import)
    }
}

fn number(element: Node<'_, '_>, name: &str) -> Result<Option<i32>> {
    let read = |text: &str| {
        let number = text.trim().parse();
        number.map_err(|_| CoreError::Format(format!("The input string '{text}' was not in a correct format.")))
    };
    element.attribute(name).map(read).transpose()
}

fn date(element: Node<'_, '_>, name: &str) -> Result<Option<NaiveDate>> {
    let read = |text: &str| {
        // Quatre, deux et deux chiffres, comme ParseExact.
        let exact = text.len() == 10;
        let date = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok().filter(|_| exact);
        date.ok_or_else(|| CoreError::Format(format!("String '{text}' was not recognized as a valid DateOnly.")))
    };
    element.attribute(name).map(read).transpose()
}

fn bad_date(text: &str) -> CoreError {
    CoreError::Format(format!("String '{text}' was not recognized as a valid DateTime."))
}

fn unknown(value: &str) -> CoreError {
    CoreError::argument(format!("Requested value '{value}' was not found."))
}
