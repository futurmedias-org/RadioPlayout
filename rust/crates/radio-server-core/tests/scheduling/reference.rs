//! Rejoue les journees ecrites par le vrai Radio.Server.Core (`rust/tools/reference-scheduling`) : memes operations sur la meme base, et memes resultats, refus, incidents,
//! lignes de base, versions de synchronisation et playlists apres chacune.
//!
//! `RADIO_REFERENCE_SHOW=dossier` ecrit ce que Rust a obtenu a cote de ce qu'attend le C#, pour les comparer.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{NaiveDate, TimeDelta};
use radio_automation::{EntryOrigin, EntryStatus, PlaylistEntry};
use radio_contracts::time::parse_date;
use radio_contracts::{
    CuePointsDto, DateTime, GridAssignmentDto, LogHourDto, RegisterVoiceTrackRequest, ScheduleConflictDto, ScreenMoveTiming, json, record,
};
use radio_server_core::CoreError;
use radio_server_core::scheduling::log_loader::{LoaderPlaylist, RegenerateRequest, ReloadRequest};
use radio_server_core::scheduling::scheduling_service::{Author, GenerationOptions, LoadedHourEdit};
use radio_server_core::scheduling::{LogLoader, SchedulingError, SchedulingService};
use radio_server_core::voice_tracking::{VoiceTrackScheduleService, VoiceTrackService};
use radio_server_data::{
    AdCampaign, AdCampaignSlot, CategoryRule, Clock, ClockSlot, ClockSlotBranch, DbProvider, Entity, GridAssignment, GridException,
    IncidentRow, LogEntryRow, LogHourRow, LogList, MusicTemplate, MusicTemplateSlot, RadioDb, RotationRules, SyncVersionRow, Value, params,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::common::{TempDir, TestDatabase, maria, sql};
use crate::support::MemoryStore;

// Resultats que le contrat ne porte pas, ecrits comme les enregistrements du C#.
record! { pub struct SimulatedHour {
    pub hour_start_utc: DateTime, pub clock: Option<String>, pub sequence: Option<String>, pub entries: i32, pub music_entries: i32, pub air_ms: i32, pub planned_ms: i32,
    pub delta_ms: i32, pub conflicts: Vec<ScheduleConflictDto>,
} }
record! { pub struct ScreenBreak {
    pub log_list_id: i32, pub code: String, pub name: String, pub offset_ms: i32, pub length_ms: i32, pub placement: i32, pub estimated: bool,
} }
record! { pub struct ScreenRemoval { pub hour: LogHourDto, pub screen_name: String, pub removed: Vec<String> } }
record! { pub struct ScreenLineRemoval {
    pub hour: LogHourDto, pub screen_name: String, pub removed: String, pub campaign: Option<String>, pub screen_emptied: bool,
} }
record! { pub struct NextHourLoad { pub added: i32, pub hour_start_utc: Option<DateTime> } }
record! { pub struct HourLoad { pub ok: bool, pub added: i32, pub expired: i32, pub replaced: i32, pub refusal: Option<String> } }
record! { pub struct LoadedHourFree { pub ok: bool, pub refusal: Option<String>, pub retimed: i32 } }
record! { pub struct Blockers { pub key: i32, pub value: Vec<String> } }

/// L'horloge de ce que le C# datait avec la vraie : son jour devient « <maintenant> » dans les textes.
fn wall_clock() -> DateTime {
    DateTime::utc(2030, 1, 1, 12, 0, 0)
}

/// Arguments JSON d'une operation.
struct Args(serde_json::Value);

impl Args {
    fn dto<T: DeserializeOwned>(&self, name: &str) -> T {
        serde_json::from_value(self.0[name].clone()).unwrap_or_else(|e| panic!("{name} : {e}"))
    }
    fn all<T: DeserializeOwned>(&self) -> T {
        serde_json::from_value(self.0.clone()).unwrap()
    }
    fn some<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        self.dto(name)
    }
    fn int(&self, name: &str) -> i32 {
        self.dto(name)
    }
    fn long(&self, name: &str) -> i64 {
        self.dto(name)
    }
    fn on(&self, name: &str) -> bool {
        self.dto(name)
    }
    fn at(&self, name: &str) -> DateTime {
        DateTime::parse(self.0[name].as_str().unwrap()).unwrap()
    }
    fn day(&self, name: &str) -> NaiveDate {
        parse_date(self.0[name].as_str().unwrap()).unwrap()
    }
    fn dates(&self, name: &str) -> Vec<DateTime> {
        self.0[name]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| DateTime::parse(d.as_str().unwrap()).unwrap())
            .collect()
    }
}

type Outcome = Result<String, SchedulingError>;

fn text<T: Serialize>(value: &T) -> Outcome {
    Ok(json::HTTP.to_string(value).unwrap())
}

struct Replay {
    db: RadioDb,
    service: SchedulingService,
    loader: LogLoader,
    voices: VoiceTrackService,
    root: String,
    stores: Vec<Arc<MemoryStore>>,
    incidents: Arc<Mutex<Vec<String>>>,
    last: BTreeMap<String, String>,
    /// Avance du C# sur les versions de synchronisation (voir [`Replay::align_versions`]).
    ahead: BTreeMap<String, i64>,
}

impl Replay {
    async fn start(db: &RadioDb, root: &TempDir) -> Self {
        let service = SchedulingService::new(db.clone()).with_clock(Arc::new(wall_clock));
        let incidents: Arc<Mutex<Vec<String>>> = Arc::default();
        let raised = incidents.clone();
        let loader = LogLoader::new(db.clone())
            .with_scheduling(service.clone())
            .with_incidents(Arc::new(move |i| {
                let entry = i.entry_id.map(|id| id.to_string()).unwrap_or_default();
                raised.lock().unwrap().push(format!("{}|{}|{entry}", i.kind, i.message));
            }));
        let stations: Vec<i32> = db
            .context()
            .query::<radio_server_data::Station>()
            .order_by("`Id`")
            .columns("`Id`")
            .await
            .unwrap();
        let stores: Vec<_> = stations.into_iter().map(|id| Arc::new(MemoryStore::new(id, db))).collect();
        for store in &stores {
            store.playlist().new_id(); // le magasin du C# en consomme un a son chargement
        }
        let mut replay = Replay {
            db: db.clone(),
            service,
            loader,
            voices: VoiceTrackService::new(db.clone(), root.join("voix")).with_clock(Arc::new(wall_clock)),
            root: root.join("voix").to_str().unwrap().to_owned(),
            stores,
            incidents,
            last: BTreeMap::new(),
            ahead: BTreeMap::new(),
        };
        replay.changes().await;
        replay
    }

    fn mask(&self, line: &str) -> String {
        let mut line = line.replace(&self.root, "$VOIX").replace('\n', "\\n");
        // « le 01/01 à 13:00 » : l'heure depend du fuseau.
        for head in ["le 01/01 à ", "le 01/01 \\u00E0 "] {
            while let Some(at) = line.find(head) {
                line.replace_range(at..at + head.len() + "13:00".len(), "le <maintenant>");
            }
        }
        line = line.replace("2030-01-01 12:00:00Z", "<maintenant>");
        if let Some(at) = line.find("\"elapsedSeconds\":") {
            let start = at + "\"elapsedSeconds\":".len();
            let end = start + line[start..].find(',').unwrap();
            line.replace_range(start..end, "0");
        }
        for name in ["generatedAtUtc", "editedAtUtc", "updatedAtUtc"] {
            let head = format!("\"{name}\":\"");
            let mut from = 0;
            while let Some(at) = line[from..].find(&head) {
                let start = from + at + head.len();
                let end = start + line[start..].find('"').unwrap();
                line.replace_range(start..end, "*");
                from = start;
            }
        }
        line
    }

    /// Ce que l'operation a change, dans l'ecriture du programme de reference.
    async fn changes(&mut self) -> Vec<String> {
        let mut now = BTreeMap::new();
        let mut db = self.db.context();
        rows::<Clock>(&mut db, &mut now, &["Id"], "Clock").await;
        rows::<ClockSlot>(&mut db, &mut now, &["Id"], "ClockSlot").await;
        rows::<ClockSlotBranch>(&mut db, &mut now, &["Id"], "ClockSlotBranch").await;
        rows::<MusicTemplate>(&mut db, &mut now, &["Id"], "MusicTemplate").await;
        rows::<MusicTemplateSlot>(&mut db, &mut now, &["Id"], "MusicTemplateSlot").await;
        rows::<GridAssignment>(&mut db, &mut now, &["Id"], "GridAssignment").await;
        rows::<GridException>(&mut db, &mut now, &["Id"], "GridException").await;
        rows::<LogList>(&mut db, &mut now, &["Id"], "LogList").await;
        rows::<RotationRules>(&mut db, &mut now, &["StationId"], "RotationRules").await;
        rows::<CategoryRule>(&mut db, &mut now, &["CategoryId"], "CategoryRule").await;
        rows::<AdCampaign>(&mut db, &mut now, &["Id"], "AdCampaign").await;
        rows::<AdCampaignSlot>(&mut db, &mut now, &["Id"], "AdCampaignSlot").await;
        rows::<LogHourRow>(&mut db, &mut now, &["Id"], "LogHourRow").await;
        rows::<LogEntryRow>(&mut db, &mut now, &["Id"], "LogEntryRow").await;
        rows::<SyncVersionRow>(&mut db, &mut now, &["StationId", "Domain"], "SyncVersionRow").await;
        rows::<IncidentRow>(&mut db, &mut now, &["Id"], "IncidentRow").await;
        type Media = (i64, String, String, Option<i32>, Option<i32>, Option<i32>, Option<i32>);
        let media: Vec<Media> = db
            .query::<radio_server_data::MediaItem>()
            .filter("`Kind` IN (0, 6)", params![])
            .columns("`Id`, `Title`, `FilePath`, `CueInMs`, `CueOutMs`, `SegueMs`, `CategoryId`")
            .await
            .unwrap();
        for (id, title, path, cue_in, cue_out, segue, category) in media {
            let [cue_in, cue_out, segue, category] =
                [cue_in, cue_out, segue, category].map(|v| v.map(|v| v.to_string()).unwrap_or_default());
            now.insert(
                format!("Media {id:06}"),
                format!(" {title}|{path}|{cue_in}|{cue_out}|{segue}|{category}"),
            );
        }
        for (s, store) in self.stores.iter().enumerate() {
            let list = store.list();
            let ids: Vec<String> = list.iter().map(|e| e.id.to_string()).collect();
            now.insert(format!("Playlist {}", s + 1), format!(" {}", ids.join(" ")));
            for e in &list {
                now.insert(format!("Playlist {} {:06}", s + 1, e.id), playlist_line(e));
            }
        }
        let mut lines = Vec::new();
        let keys: std::collections::BTreeSet<&String> = now.keys().chain(self.last.keys()).collect();
        for key in keys {
            match (self.last.get(key), now.get(key)) {
                (before, Some(after)) if before != Some(after) => lines.push(self.mask(&format!("+ {key}{after}"))),
                (Some(_), None) => lines.push(self.mask(&format!("- {key}"))),
                _ => {}
            }
        }
        self.last = now;
        lines
    }

    async fn step(&mut self, name: &str, args: &Args) -> Vec<String> {
        let outcome = self.run(name, args).await;
        let mut lines: Vec<String> = self.incidents.lock().unwrap().drain(..).map(|i| format!("i {i}")).collect();
        lines.push(match outcome {
            Ok(result) => format!("= {result}"),
            Err(SchedulingError::Core(CoreError::Db(_))) => "! panne".to_owned(),
            Err(error) => {
                let kind = match &error {
                    SchedulingError::GenerationBusy(_) => "busy",
                    SchedulingError::ScreenMoveCut(_) => "cut",
                    SchedulingError::LoadedHourFree(_) => "loadedfree",
                    SchedulingError::Core(CoreError::NotFound(_)) => "notfound",
                    SchedulingError::Core(CoreError::Argument(_)) => "argument",
                    SchedulingError::Core(CoreError::InvalidOperation(_)) => "invalid",
                    SchedulingError::Core(_) => "panne",
                };
                format!("! {kind} {error}")
            }
        });
        for line in &mut lines {
            *line = self.mask(line);
        }
        for store in &self.stores {
            assert!(store.flush(Duration::from_secs(5)).await);
        }
        lines.extend(self.changes().await);
        lines
    }

    /// Placer, retirer ou remplir une voix se fait en une transaction ici, en deux ou trois dans le C# : la version de synchronisation y avance une fois au lieu de deux.
    /// Seul « a change » compte pour les postes ; l'ecart est donc retenu pour ces operations, et refuse pour toutes les autres.
    fn align_versions(&mut self, operation: &str, expected: &[&str], got: &mut [String]) {
        let voice = operation.starts_with("voice_");
        for line in got.iter_mut().filter(|l| l.starts_with("+ SyncVersionRow ")) {
            let (head, version) = line.rsplit_once('=').unwrap();
            let mut version: i64 = version.parse().unwrap();
            let ahead = self.ahead.entry(head.to_owned()).or_default();
            let wanted = expected
                .iter()
                .find_map(|l| l.strip_prefix(head)?.strip_prefix('=')?.parse::<i64>().ok());
            if let Some(wanted) = wanted.filter(|_| voice) {
                *ahead = (wanted - version).max(*ahead);
            }
            version += *ahead;
            *line = format!("{head}={version}");
        }
    }

    async fn run(&self, name: &str, a: &Args) -> Outcome {
        let svc = &self.service;
        let station = || a.int("station");
        let hour = || a.at("hour");
        let store = |id: i32| -> Arc<dyn LoaderPlaylist> { self.stores[id as usize - 1].clone() };
        let sam = Author::new("Sam", Some("Poste 1"));
        let (by, from) = (Some("Sam"), Some("Poste 1"));
        let owned = |s: &str| Some(s.to_owned());
        match name {
            "sql" => {
                let rows = self.db.context().execute(&a.dto::<String>("sql"), &params![]).await?;
                text(&rows)
            }
            "save_template" => text(&svc.save_template(&a.all()).await?),
            "save_clock" => text(&svc.save_clock(&a.dto("dto"), a.some::<String>("contract").as_deref()).await?),
            "save_list" => text(&svc.save_list(&a.all()).await?),
            "set_grid" => {
                svc.set_grid(station(), &a.dto::<Vec<GridAssignmentDto>>("cells")).await?;
                text(&true)
            }
            "save_rules" => {
                svc.save_rules(station(), &a.dto("dto")).await?;
                text(&true)
            }
            "save_category_rule" => {
                svc.save_category_rule(&a.all()).await?;
                text(&true)
            }
            "save_campaign" => text(&svc.save_campaign(&a.all()).await?),
            "add_exception" => text(&svc.add_exception(station(), &a.dto("dto")).await?),
            "default_programming" => text(&svc.create_default_programming(station(), &a.dto::<String>("code")).await?),
            "clocks" => text(&svc.clocks(station()).await?),
            "templates" => text(&svc.templates(station()).await?),
            "grid" => text(&svc.grid(station(), Some(0)).await?),
            "copy_day" => {
                svc.copy_day(station(), a.int("from"), a.int("to"), 0).await?;
                text(&true)
            }
            "campaigns" => text(&svc.campaigns(station(), true).await?),
            "exceptions" => text(&svc.exceptions(station(), None, None).await?),
            "rules" => text(&svc.rules(station()).await?),
            "category_rules" => text(&svc.category_rules(station()).await?),
            "lists" => text(&svc.lists(station()).await?),
            "generate" => {
                let hours: Option<Vec<i32>> = a.some("hours");
                let options = GenerationOptions {
                    overwrite: a.on("overwrite"),
                    seed: a.some("seed"),
                    log_list_id: a.int("list"),
                    keep_manual: a.on("keep"),
                    requested_by: a.some("by"),
                    requested_from: owned("Studio"),
                    all_lists: a.on("all"),
                    local_hours: hours.map(|h| (h[0], h[1])),
                    ..Default::default()
                };
                text(&svc.generate(station(), a.at("from"), a.at("to"), &options).await?)
            }
            "regenerate_hour" => text(&svc.regenerate_hour(station(), hour(), a.some("seed"), a.int("list"), None).await?),
            "preview" => text(&svc.preview(station(), a.at("from"), a.at("to"), a.int("list")).await?),
            "simulate" => {
                let hours = svc.simulate(station(), a.at("from"), a.at("to"), a.some("seed")).await?;
                let hours: Vec<SimulatedHour> = hours
                    .into_iter()
                    .map(|h| SimulatedHour {
                        hour_start_utc: h.hour_start_utc,
                        clock: h.clock,
                        sequence: h.sequence,
                        entries: h.entries as i32,
                        music_entries: h.music_entries as i32,
                        air_ms: h.air_ms as i32,
                        planned_ms: h.planned_ms,
                        delta_ms: h.delta_ms,
                        conflicts: h.conflicts,
                    })
                    .collect();
                text(&hours)
            }
            "grid_for_hour" => {
                let sources = svc.grid_for_hour(station(), hour()).await?;
                text(&[sources.clock, sources.sequence, Some(sources.stamp)])
            }
            "export" => Ok(svc
                .export_hour(station(), hour(), &a.dto::<String>("format"), a.int("list"))
                .await?),
            "import" => text(
                &svc.import_hour(station(), hour(), &a.dto::<String>("content"), a.int("list"), sam)
                    .await?,
            ),
            "hours" => text(
                &svc.hours(station(), a.at("from"), a.at("to"), a.on("entries"), a.int("list"))
                    .await?,
            ),
            "voice_schedule" => {
                let schedule = VoiceTrackScheduleService::new(self.db.clone());
                text(&schedule.get(station(), a.day("from"), a.day("to"), Some(a.at("now"))).await?)
            }
            "screens_to_come" => {
                let screens = svc.screens_to_come(station(), hour(), a.at("now")).await?;
                let screens: Vec<ScreenBreak> = screens
                    .into_iter()
                    .map(|s| ScreenBreak {
                        log_list_id: s.log_list_id,
                        code: s.code,
                        name: s.name,
                        offset_ms: s.offset_ms,
                        length_ms: s.length_ms,
                        placement: s.placement as i32,
                        estimated: s.estimated,
                    })
                    .collect();
                text(&screens)
            }
            "insert" | "remove" | "move" | "replace" => self.edit(name, a).await,
            "bulk_remove" => text(&svc.remove_entries(station(), &a.dto::<Vec<i64>>("ids"), a.at("now"), sam).await?),
            "set_free" => text(&svc.set_hour_free(station(), hour(), a.on("free"), a.at("now"), sam).await?),
            "screen_remove" => {
                let r = svc
                    .remove_screen_from_hour(station(), hour(), a.int("list"), a.at("now"), sam)
                    .await?;
                text(&ScreenRemoval {
                    hour: r.hour,
                    screen_name: r.screen_name,
                    removed: r.removed,
                })
            }
            "screen_remove_line" => {
                let r = svc
                    .remove_screen_line_from_hour(station(), hour(), a.int("list"), a.long("entry"), a.at("now"), sam)
                    .await?;
                text(&ScreenLineRemoval {
                    hour: r.hour,
                    screen_name: r.screen_name,
                    removed: r.removed,
                    campaign: r.campaign,
                    screen_emptied: r.screen_emptied,
                })
            }
            "screen_preview_move" => text(
                &svc.preview_screen_move(station(), hour(), a.int("list"), a.int("position"), a.at("now"))
                    .await?,
            ),
            "screen_move" => {
                let timing: ScreenMoveTiming = a.dto("timing");
                text(
                    &svc.move_screen_in_hour(
                        station(),
                        hour(),
                        a.int("list"),
                        a.int("position"),
                        a.some("version"),
                        a.at("now"),
                        sam,
                        timing,
                    )
                    .await?,
                )
            }
            "delete_template" => text(&svc.delete_template(station(), a.int("template")).await?),
            "delete_clock" => text(&svc.delete_clock(station(), a.int("clock")).await?),
            "delete_list" => text(&svc.delete_list(station(), a.int("list")).await?),
            "template_blockers" => {
                let blockers: BTreeMap<_, _> = svc.template_delete_blockers(station()).await?.into_iter().collect();
                text(&blockers.into_iter().map(|(key, value)| Blockers { key, value }).collect::<Vec<_>>())
            }
            "campaign_report" => text(&svc.campaign_report(station(), a.int("campaign"), a.at("from"), a.at("to")).await?),
            "voice_after" => {
                let (cues, duck) = (a.some::<CuePointsDto>("cues"), a.some("duck"));
                let hour = self
                    .voices
                    .insert_into_log(station(), a.long("entry"), a.long("voice"), cues.as_ref(), duck.as_ref(), by, from);
                text(&hour.await?)
            }
            "voice_before" => {
                let duck = a.some("duck");
                text(
                    &self
                        .voices
                        .insert_before_in_log(station(), a.long("entry"), a.long("voice"), duck.as_ref(), by, from)
                        .await?,
                )
            }
            "voice_overlay" => {
                let overlay = a.some("overlay");
                text(
                    &self
                        .voices
                        .set_overlay(station(), a.long("entry"), overlay.as_ref(), by, from)
                        .await?,
                )
            }
            "voice_clear" => text(&self.voices.clear_slot(station(), a.long("entry"), by, from).await?),
            "voice_fill" => {
                let (cues, duck) = (a.some::<CuePointsDto>("cues"), a.some("duck"));
                let hour = self
                    .voices
                    .fill_slot(station(), a.long("entry"), a.long("voice"), cues.as_ref(), duck.as_ref(), by, from);
                text(&hour.await?)
            }
            "voice_register" => {
                let request: RegisterVoiceTrackRequest = a.all();
                let wav = wav(request.duration_ms);
                text(&self.voices.register_and_insert(&request, wav.as_slice(), false, by, from).await?)
            }
            "load_due" => {
                let horizon = TimeDelta::minutes(a.int("horizon").into());
                let store = store(station());
                text(&self.loader.load_due_hours(station(), &store, a.at("now"), horizon).await?)
            }
            "load_next" => {
                let next = self.loader.load_next_hour(station(), &store(station()), a.at("now")).await?;
                text(&NextHourLoad {
                    added: next.added as i32,
                    hour_start_utc: next.hour_start_utc,
                })
            }
            "load_hour" => {
                let load = self
                    .loader
                    .load_hour(station(), &store(station()), hour(), a.at("now"), a.on("current"))
                    .await?;
                text(&HourLoad {
                    ok: load.ok,
                    added: load.added as i32,
                    expired: load.expired as i32,
                    replaced: load.replaced as i32,
                    refusal: load.refusal,
                })
            }
            "realign" => {
                let moved = self
                    .loader
                    .realign_after_free_hours(station(), &store(station()), a.at("now"))
                    .await?;
                text(&moved.map_or(-1, |n| n as i32))
            }
            "release" => text(
                &self
                    .loader
                    .release_removed_hours(station(), &store(station()), a.dates("hours"), a.at("now"))
                    .await?,
            ),
            "regenerate" => {
                let now = a.at("now");
                let request = RegenerateRequest {
                    confirmed: a.on("confirmed"),
                    preview_token: a.some("token"),
                    requested_by: owned("Sam"),
                    requested_from: owned("Poste 1"),
                    seed: a.some("seed"),
                    ..Default::default()
                };
                let clock: radio_server_encoders::UtcNow = Arc::new(move || now);
                text(
                    &self
                        .loader
                        .regenerate_loaded_hour(station(), &store(station()), hour(), &clock, &request)
                        .await?,
                )
            }
            "reload" => {
                let now = a.at("now");
                let request = ReloadRequest {
                    confirmed: a.on("confirmed"),
                    preview_token: a.some("token"),
                    keep_manual: a.on("keep"),
                    requested_by: owned("Sam"),
                    requested_from: owned("Poste 1"),
                    ..Default::default()
                };
                let clock: radio_server_encoders::UtcNow = Arc::new(move || now);
                text(
                    &self
                        .loader
                        .reload_loaded_hour(station(), &store(station()), hour(), &clock, &request)
                        .await?,
                )
            }
            "loaded_free" => {
                let now = a.at("now");
                let clock: radio_server_encoders::UtcNow = Arc::new(move || now);
                let free = self
                    .loader
                    .set_loaded_hour_free(station(), &store(station()), hour(), a.on("free"), &clock, None, by, from)
                    .await?;
                text(&LoadedHourFree {
                    ok: free.ok,
                    refusal: free.refusal,
                    retimed: free.retimed as i32,
                })
            }
            "air" => {
                let states: Vec<Vec<serde_json::Value>> = a.dto("states");
                self.stores[station() as usize - 1].edit(|list| {
                    for state in &states {
                        let entry = list.iter().find(|e| e.id() == state[0].as_i64().unwrap());
                        let Some(entry) = entry else { continue }; // deja signale : la playlist differe
                        let date = |v: &serde_json::Value| v.as_str().map(|d| DateTime::parse(d).unwrap());
                        entry.update(|e| {
                            e.status = [
                                EntryStatus::Queued,
                                EntryStatus::Loaded,
                                EntryStatus::Playing,
                                EntryStatus::Played,
                                EntryStatus::Skipped,
                            ][state[1].as_u64().unwrap() as usize];
                            e.started_at_utc = date(&state[2]);
                            e.ended_at_utc = date(&state[3]);
                        });
                    }
                });
                text(&true)
            }
            "playlist_remove" => text(&store(station()).playlist().remove(a.long("id"))),
            "playlist_insert" => {
                let ms = a.int("ms");
                let entry = PlaylistEntry {
                    title: a.dto("title"),
                    file_path: "/m/annonce.wav".into(),
                    duration_ms: ms,
                    cues: CuePointsDto {
                        cue_out_ms: Some(ms),
                        ..Default::default()
                    },
                    origin: EntryOrigin::Manual,
                    ..Default::default()
                };
                text(&store(station()).playlist().insert(a.int("index") as usize, entry).id())
            }
            "playlist_clear" => {
                store(station()).playlist().clear();
                text(&true)
            }
            other => panic!("operation inconnue : {other}"),
        }
    }

    async fn edit(&self, name: &str, a: &Args) -> Outcome {
        let station = a.int("station");
        let by: Option<String> = a.some("by");
        let author = Author {
            by: by.as_deref(),
            from: Some("Poste 1"),
        };
        let live = a
            .on("live")
            .then(|| LoadedHourEdit::new(Some(self.stores[station as usize - 1].list()), a.at("now")));
        let live = live.as_ref();
        let hour = match name {
            "insert" => {
                let edit = self.service.insert_entry(
                    station,
                    a.at("hour"),
                    a.int("position"),
                    a.long("item"),
                    a.int("list"),
                    author,
                    live,
                );
                edit.await?
            }
            "remove" => self.service.remove_entry(station, a.long("entry"), author, live).await?,
            "move" => self.service.move_entry(station, a.long("entry"), a.int("to"), author, live).await?,
            _ => {
                self.service
                    .replace_entry(station, a.long("entry"), a.some("item"), a.some("seed"), author, live)
                    .await?
            }
        };
        text(&hour)
    }
}

/// `Script.Wav` du C# : silence 16 bits, mono, 8 kHz.
fn wav(ms: i32) -> Vec<u8> {
    let size = ms as u32 * 16;
    let mut out = Vec::with_capacity(44 + size as usize);
    out.extend(b"RIFF");
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1u16.to_le_bytes(), 1u16.to_le_bytes()].concat());
    out.extend([8000u32.to_le_bytes(), 16_000u32.to_le_bytes()].concat());
    out.extend([2u16.to_le_bytes(), 16u16.to_le_bytes()].concat());
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    out.resize(44 + size as usize, 0);
    out
}

fn date(d: DateTime) -> String {
    let naive = d.naive();
    if naive.format("%Y").to_string().as_str() < "2031" {
        return "*".into();
    }
    format!("{}.{:07}", naive.format("%Y-%m-%dT%H:%M:%S"), d.ticks() % 10_000_000)
}

/// Une valeur comme `State.Text` ; `None` : rien n'est ecrit.
fn value(v: &Value) -> Option<String> {
    Some(match v {
        Value::Null => return None,
        Value::Bool(b) => if *b { "1" } else { "0" }.to_owned(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        Value::Double(f) => f.to_string(),
        Value::Text(t) => t.replace('\n', "\\n"),
        Value::DateTime(d) => date(*d),
        Value::Date(d) => d.format("%Y-%m-%d").to_string(),
        other => panic!("valeur non prevue : {other:?}"),
    })
}

async fn rows<T: Entity>(db: &mut radio_server_data::RadioDbContext, now: &mut BTreeMap<String, String>, key: &[&str], name: &str) {
    let mut columns: Vec<(usize, &str)> = T::columns().iter().copied().enumerate().collect();
    columns.sort_by_key(|(_, name)| *name);
    for row in db.query::<T>().to_list().await.unwrap() {
        let values = row.values();
        let (mut id, mut text) = (Vec::new(), String::new());
        for (i, column) in &columns {
            let Some(v) = value(&values[*i]) else { continue };
            if key.contains(column) {
                id.push(format!("{v:0>6}"));
            } else {
                text += &format!(" {column}={v}");
            }
        }
        now.insert(format!("{name} {}", id.join(" ")), text);
    }
}

/// `State.Line` du C#.
fn playlist_line(e: &PlaylistEntry) -> String {
    let http = |v: Option<String>| v;
    let mut line = format!(
        " {:?}/{:?}/{:?}/{:?} {}|{}|{}",
        e.status, e.timing, e.origin, e.kind, e.artist, e.title, e.file_path
    );
    let mut add = |name: &str, v: Option<String>| {
        if let Some(v) = http(v) {
            line += &format!(" {name}={v}");
        }
    };
    add("media", e.media_item_id.map(|v| v.to_string()));
    add("dur", Some(e.duration_ms.to_string()));
    add("fade", Some(e.fade_out_ms.to_string()));
    add("cues", Some(json::HTTP.to_string(&e.cues).unwrap()));
    add("fixed", e.fixed_time_utc.map(date));
    add("sched", e.scheduled_at_utc.map(date));
    add("start", e.started_at_utc.map(date));
    add("end", e.ended_at_utc.map(date));
    add("hour", e.log_hour_utc.map(date));
    add("screen", e.screen.clone());
    add("note", e.note.clone());
    add("overlay", e.overlay.as_ref().map(|o| json::HTTP.to_string(o).unwrap()));
    add("duck", e.duck.as_ref().map(|d| json::HTTP.to_string(d).unwrap()));
    add("anchor", e.air_anchor_utc.map(date));
    add("stopped", e.air_stopped_at_utc.map(date));
    line
}

fn read(path: &Path) -> String {
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text
}

async fn replay(name: &str, db: &RadioDb) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/scheduling");
    replay_file(&folder.join(name.to_owned() + ".gz"), db).await;
}

/// D'autres journees, au hasard (« reference-scheduling hasard ») : dossier `RADIO_REFERENCE_EXTRA`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn extra() {
    let Ok(folder) = std::env::var("RADIO_REFERENCE_EXTRA") else {
        return;
    };
    let files = std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path());
    let runs = files.map(|file| {
        tokio::spawn(async move {
            let base = TestDatabase::new().await;
            replay_file(&file, &base.db).await;
        })
    });
    let failed = futures_util::future::join_all(runs).await.iter().filter(|r| r.is_err()).count();
    assert_eq!(failed, 0, "journees differentes");
}

/// Mesure (« reference-scheduling bench » pour le C#) : une journee de 24 h, toutes les listes, sur une copie de la base que ce programme ecrit dans `RADIO_REF_BENCH_DB`.
#[tokio::test]
async fn timings() {
    let Ok(file) = std::env::var("RADIO_REF_BENCH_DB") else { return };
    let dir = TempDir::new("mesure");
    let copy = dir.join("radio.db");
    std::fs::copy(file, &copy).unwrap();
    let db = RadioDb::open(DbProvider::Sqlite, &format!("Data Source={}", copy.display())).unwrap();
    let service = SchedulingService::new(db);
    let start = DateTime::utc(2031, 5, 12, 4, 0, 0);
    let options = GenerationOptions {
        seed: Some(42),
        all_lists: true,
        ..Default::default()
    };
    for day in 0..6 {
        let begun = std::time::Instant::now();
        let report = service.generate(1, start, start + TimeDelta::days(1), &options).await.unwrap();
        println!("journee {day} : {} ms, {} elements", begun.elapsed().as_millis(), report.entries);
    }
}

async fn replay_file(path: &Path, db: &RadioDb) {
    let name = path.file_stem().unwrap().to_str().unwrap();
    let text = read(path);
    let (seed, script) = text.split_at(text.find("\n> ").unwrap() + 1);
    for line in seed.lines() {
        sql(db, line.strip_prefix("D ").unwrap()).await;
    }
    let root = TempDir::new("reference-voix");
    let mut replay = Replay::start(db, &root).await;
    let show = std::env::var("RADIO_REFERENCE_SHOW").ok();
    let (mut all_expected, mut all_got) = (String::new(), String::new());
    let mut differences = 0;
    let mut first = String::new();
    for step in script[2..].split("\n> ") {
        let (head, expected) = step.split_once('\n').unwrap();
        let (operation, args) = head.split_once(' ').unwrap();
        let mut got = replay.step(operation, &Args(serde_json::from_str(args).unwrap())).await;
        // Le programme de reference note l'incident au moment ou il est leve : avant le resultat.
        let mut expected: Vec<&str> = expected.lines().collect();
        for line in &mut expected {
            if line.starts_with("! DbUpdateException") {
                *line = "! panne"; // le texte est celui de la base
            }
        }
        sort_changes(&mut got);
        expected.sort_by_key(|l| change_key(l));
        replay.align_versions(operation, &expected, &mut got);
        if show.is_some() {
            all_expected += &format!("> {head}\n{}\n", expected.join("\n"));
            all_got += &format!("> {head}\n{}\n", got.join("\n"));
        }
        if got != expected {
            differences += 1;
            if first.is_empty() {
                first = compare(head, &expected, &got);
            }
        }
    }
    if let Some(dir) = show {
        std::fs::write(Path::new(&dir).join(format!("{name}.csharp")), all_expected).unwrap();
        std::fs::write(Path::new(&dir).join(format!("{name}.rust")), all_got).unwrap();
    }
    assert!(
        differences == 0,
        "{name} : {differences} operation(s) differente(s), la premiere :\n{first}"
    );
}

/// L'ordre des lignes de base ne compte pas ; le reste garde le sien, devant.
fn change_key(line: &str) -> String {
    if line.starts_with("+ ") || line.starts_with("- ") {
        line[2..].to_owned()
    } else {
        String::new()
    }
}

fn sort_changes(lines: &mut [String]) {
    lines.sort_by_key(|l| change_key(l));
}

fn compare(head: &str, expected: &[&str], got: &[String]) -> String {
    let mut out = format!("> {}\n", head.chars().take(600).collect::<String>());
    let cut = |s: &str| s.chars().take(900).collect::<String>();
    let mut shown = 0;
    for line in expected.iter().filter(|l| !got.iter().any(|g| g == *l)).take(6) {
        out += &format!("  C#   {}\n", cut(line));
        shown += 1;
    }
    for line in got.iter().filter(|l| !expected.contains(&l.as_str())).take(6) {
        out += &format!("  Rust {}\n", cut(line));
        shown += 1;
    }
    if shown == 0 {
        out += "  memes lignes, autre ordre\n";
    }
    out
}

macro_rules! scenarios {
    ($($test:ident $name:literal,)*) => {
        mod sqlite {
            $( #[tokio::test] async fn $test() {
                let base = super::TestDatabase::new().await;
                super::replay($name, &base.db).await;
            } )*
        }

        mod mariadb {
            $( #[tokio::test] async fn $test() {
                let Some(base) = super::maria().await else { return };
                super::replay($name, &base.db).await;
                base.drop().await;
            } )*
        }
    };
}

scenarios! {
    paris_spring "paris-printemps",
    paris_autumn "paris-automne",
    new_york "new-york",
    india "inde",
    sydney "sydney",
    month_end "mois",
    editing "edition",
    on_air "antenne",
    on_air_london "antenne-2",
    reunion "reunion",
}
