//! L'antenne d'une station sur une base neuve : evenements et actions, playlist en base, bouche-trous et secours tires, lectures du flux de secours, textes de sante.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::playlist_dto_mapping::{from_dto, to_dto};
use radio_automation::{EntryStatus, GapFillRequest, PlaylistEntry};
use radio_contracts::{DateTime, EncoderProfileDto, EncoderState, EncoderStatusDto, EventDto, ItemKind, PlaylistEntryDto, json};
use radio_server_core::actions::EventService;
use radio_server_core::encoders::{EncoderProfileService, HouseIcecastOptions, StationEncoderRunner};
use radio_server_core::health::{AirFillOptions, AirFillService, AirFillSettings, describe_level};
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::scheduling_service::{Author, GenerationOptions};
use radio_server_core::secours::{
    IcecastStatusSample, SecoursCoverage, SecoursReader, SecoursReadiness, SecoursStationInfo, secours_profile, select_primary,
};
use radio_server_core::{DurableWriter, PlaylistStore, Result};
use radio_server_data::{
    AirLock, Category, MediaItem, MediaItemCategory, PlaylistEntryRow, RadioDb, ServerSettingsStore, Station, hash_path, params,
};
use regex::Regex;
use serde_json::Value;
use uuid::Uuid;

use super::{flag, or_empty, or_null, refusal, text};
use crate::common::playout::fast_writer;
use crate::common::{TestDatabase, assert_golden, clean_now, dump, golden};

fn noon() -> DateTime {
    DateTime::utc(2026, 9, 21, 10, 0, 0)
}

struct Air {
    base: TestDatabase,
    writer: Arc<DurableWriter>,
    store: PlaylistStore,
}

fn dto<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    json::WEB.from_str(&value.to_string()).unwrap()
}

fn as_json<T: serde::Serialize + ?Sized>(value: &T) -> String {
    json::WEB.to_string(value).unwrap()
}

fn int(a: &Value, key: &str) -> Option<i32> {
    a.get(key).and_then(Value::as_i64).map(|n| n.try_into().unwrap())
}

fn at(a: &Value, key: &str) -> DateTime {
    dto(&a[key])
}

fn entries(entries: &[PlaylistEntry]) -> String {
    as_json(&entries.iter().map(to_dto).collect::<Vec<PlaylistEntryDto>>())
}

/// Le prochain depart depend de l'instant de l'execution.
fn event(e: &EventDto) -> String {
    static NEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""nextUtc":"[^"]*""#).unwrap());
    NEXT.replace(&as_json(e), r#""nextUtc":<date>"#).into_owned()
}

fn lines<T>(rows: &[T], line: impl FnMut(&T) -> String) -> String {
    rows.iter().map(line).collect::<Vec<_>>().join("\n")
}

impl Air {
    /// Deux stations ; pour la premiere, six categories (dont deux hors antenne), cent titres et trois heures de log.
    async fn new() -> Self {
        let base = TestDatabase::new().await;
        let mut db = base.db.context();
        for code in ["RADIO", "AUTRE"] {
            let mut station = Station {
                code: code.into(),
                name: format!("Station {code}"),
                time_zone: "Europe/Paris".into(),
                ..Default::default()
            };
            db.add(&mut station).await.unwrap();
        }
        let categories = [
            ("MUS", "Musique", ItemKind::Music, None),
            ("GOLD", " Classiques ", ItemKind::Music, Some(1)),
            ("CLUB", "", ItemKind::Music, None),
            ("JIN", "Jingles", ItemKind::Jingle, None),
            ("Z_HORS", "Hors diffusion", ItemKind::Music, None),
            ("CORB", "> Corbeille", ItemKind::Music, Some(1)),
        ];
        for (code, name, kind, parent_id) in categories {
            let mut category = Category {
                station_id: 1,
                code: code.into(),
                name: name.into(),
                kind,
                parent_id,
                ..Default::default()
            };
            db.add(&mut category).await.unwrap();
        }
        for i in 0..100 {
            let category = 1 + i % 6;
            let ms = match (i, category) {
                (6, _) => 3_600_000, // une emission : jamais un bouche-trou
                (_, 4) => 5000 + i * 100,
                _ => 150_000 + i * 37 % 60 * 1000,
            };
            let path = format!("/m/{i}.mp3");
            let mut item = MediaItem {
                station_id: 1,
                category_id: Some(category),
                kind: if category == 4 { ItemKind::Jingle } else { ItemKind::Music },
                file_path_hash: hash_path(&path),
                file_path: path,
                title: format!("Titre {i:03}"),
                artist: format!("Artiste {}", i % 23),
                search_text: "x".into(),
                duration_ms: ms,
                auto_cue_out_ms: Some(ms),
                auto_segue_ms: Some(ms - 3000),
                replay_gain_db: Some(-f64::from(i % 5) / 2.0),
                energy: Some(1 + i % 10),
                added_at: noon(),
                updated_at: noon(),
                ..Default::default()
            };
            db.add(&mut item).await.unwrap();
        }
        for media_item_id in [5, 7] {
            let mut also = MediaItemCategory {
                media_item_id,
                category_id: 3,
                added_at: noon(),
            };
            db.add(&mut also).await.unwrap();
        }
        drop(db);
        let scheduling = SchedulingService::new(base.db.clone());
        scheduling.create_default_programming(1, "STD").await.unwrap();
        let options = GenerationOptions {
            seed: Some(3),
            ..Default::default()
        };
        scheduling
            .generate(1, noon(), noon() + TimeDelta::hours(3), &options)
            .await
            .unwrap();
        let writer = fast_writer(&base.db);
        let store = PlaylistStore::new(1, &base.db, Arc::clone(&writer));
        store.load().await.unwrap();
        Air { base, writer, store }
    }

    fn db(&self) -> &RadioDb {
        &self.base.db
    }

    async fn flush(&self) {
        assert!(self.writer.flush(Duration::from_secs(20)).await);
    }

    /// Un service neuf a chaque demande : le tirage repart de sa graine.
    fn fill(&self, a: &Value) -> AirFillService {
        let now = at(a, "at");
        let options = AirFillOptions {
            emergency_category_id: int(a, "cli"),
            seed: int(a, "seed"),
            utc_now: Arc::new(move || now),
            ..Default::default()
        };
        AirFillService::new(1, "RADIO", Arc::clone(self.store.playlist()), self.db(), options)
    }

    async fn station_info(&self) -> Result<SecoursStationInfo> {
        let codes = ["RADIO".to_owned()];
        Ok(SecoursReader::new(self.db()).read_stations(Some(&codes)).await?.remove(0))
    }

    async fn run(&mut self, what: &str, a: &Value) -> Result<Option<String>> {
        let station = int(a, "station").unwrap_or(1);
        let events = EventService::new(self.db());
        let reader = SecoursReader::new(self.db());
        let profiles = EncoderProfileService::new(self.db());
        let playlist = Arc::clone(self.store.playlist());
        let name = || text(a, "name").unwrap();
        let removed = |done: bool| flag(done).to_owned();
        Ok(Some(match what {
            "evenement" => event(&events.save_event(&dto(a), Some("prog")).await?),
            "liaison" => as_json(&events.save_binding(&dto(a)).await?),
            "liste" => as_json(&events.save_list(&dto(a)).await?),
            "evenements" => lines(&events.get_events(station).await?, event),
            "liaisons" => as_json(&events.get_bindings(station).await?),
            "listes" => as_json(&events.get_lists(station).await?),
            "definitions" => {
                let d = events.load_definitions(station).await?;
                let mut all = Vec::new();
                for e in &d.events {
                    let schedule = as_json(&e.schedule.to_dto());
                    let (list, xml) = (or_empty(e.actions.name.as_ref()), e.actions.to_xml().unwrap());
                    all.push(format!("{}|{}|{}|{schedule}|{list}|{xml}", e.id, e.name, flag(e.is_enabled)));
                }
                for b in &d.bindings {
                    let (name, list) = (or_empty(b.name.as_ref()), or_empty(b.actions.name.as_ref()));
                    let (enabled, xml) = (flag(b.is_enabled), b.actions.to_xml().unwrap());
                    all.push(format!("{}|{:?}|{}|{name}|{enabled}|{list}|{xml}", b.id, b.kind, b.key));
                }
                all.extend(
                    d.lists
                        .iter()
                        .map(|l| format!("{}|{}", or_empty(l.name.as_ref()), l.to_xml().unwrap())),
                );
                all.join("\n")
            }
            "declenche" => {
                events.mark_fired(int(a, "id").unwrap().into(), at(a, "at")).await;
                return Ok(None);
            }
            "export" => events.export_xml(station).await?,
            "copie" | "import" => {
                let xml = match text(a, "xml") {
                    Some(xml) => xml.to_owned(),
                    None => events.export_xml(1).await?,
                };
                let replace = a.get("replace").is_some_and(|r| r.as_bool().unwrap());
                let done = events.import_xml(station, &xml, replace).await?;
                format!("({}, {}, {})", done.events, done.bindings, done.lists)
            }
            "evenement-supprime" => removed(events.delete_event(1, name()).await?),
            "liaison-supprimee" => removed(events.delete_binding(1, int(a, "id").unwrap().into()).await?),
            "liste-supprimee" => removed(events.delete_list(1, name()).await?),

            "reglage" => {
                let key = match text(a, "key").unwrap() {
                    "court" => ServerSettingsStore::filler_short_key("RADIO"),
                    "long" => ServerSettingsStore::filler_long_key("RADIO"),
                    _ => ServerSettingsStore::emergency_category_key("RADIO"),
                };
                let settings = ServerSettingsStore::new(self.db());
                settings.set(&key, text(a, "value").unwrap()).await?;
                return Ok(None);
            }
            "reglages" => {
                let mut db = self.db().context();
                let row = db.query::<Station>().filter("`Id` = ?", params![1]).first().await?.unwrap();
                AirFillSettings::describe(self.db(), &row, text(a, "cli")).await?.join("\n")
            }
            "trou" => {
                let ms = int(a, "gapMs").unwrap();
                let request = GapFillRequest {
                    gap: TimeSpan::from_millis(ms.into()),
                    gap_start_utc: at(a, "at"),
                    hard_time_utc: at(a, "at") + TimeDelta::milliseconds(ms.into()),
                };
                let fill = self.fill(a).pick_gap_filler(&request).await?;
                return Ok(fill.map(|f| format!("{}\n{}", or_empty(f.source.as_ref()), entries(&f.entries))));
            }
            "secours" => {
                let before = playlist.snapshot().len();
                let added = self.fill(a).emergency_fill(int(a, "count").unwrap() as usize).await?;
                format!("{added}\n{}", entries(&playlist.snapshot()[before..]))
            }

            "lignes" => {
                let added: Vec<PlaylistEntryDto> = dto(a);
                playlist.append_range(added.iter().map(from_dto));
                entries(&playlist.snapshot())
            }
            "jouees" => {
                let second = |i: i32| Some(noon() + TimeDelta::seconds(i.into()));
                playlist.append_range((0..int(a, "count").unwrap()).map(|i| PlaylistEntry {
                    title: format!("Joué {i}"),
                    file_path: "/m/x.mp3".into(),
                    duration_ms: 1000,
                    status: EntryStatus::Played,
                    started_at_utc: second(i),
                    ended_at_utc: second(i + 1),
                    air_anchor_utc: second(i),
                    ..Default::default()
                }));
                return Ok(None);
            }
            "retire" => {
                let title = text(a, "title").unwrap();
                playlist.mutate(|list| list.retain(|e| e.title() != title));
                return Ok(None);
            }
            "recharge" => {
                self.flush().await;
                self.store = PlaylistStore::new(1, self.db(), Arc::clone(&self.writer));
                entries(&self.store.load().await?.snapshot())
            }
            "base" => {
                self.flush().await;
                let mut db = self.db().context();
                let rows = db.query::<PlaylistEntryRow>().order_by("`Sequence`, `Id`").to_list().await?;
                lines(&rows, |r| {
                    let (id, sequence, title, status) = (r.id, r.sequence, &r.title, r.status);
                    format!("{id}|{sequence}|{title}|{status}|{}|{}|{}", r.timing, r.gain_db, r.fade_out_ms)
                })
            }

            "sortie" => as_json(&profiles.save(&dto(a)).await?),
            "relais" => return profiles.set_relay(1, name(), text(a, "mount")).await,
            "verrou" => {
                let mut lock = AirLock {
                    station_id: 1,
                    holder_kind: int(a, "kind").unwrap(),
                    holder_id: Some("poste".into()),
                    holder_name: Some(name().into()),
                    token: Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap(),
                    acquired_at_utc: Some(at(a, "at")),
                    lease_until_utc: Some(at(a, "at") + TimeDelta::seconds(int(a, "seconds").unwrap().into())),
                    row_version: 1,
                    ..Default::default()
                };
                self.db().context().add(&mut lock).await?;
                return Ok(None);
            }
            "stations" => {
                let codes: Option<Vec<String>> = a.get("codes").map(dto);
                let stations = reader.read_stations(codes.as_deref()).await?;
                lines(&stations, |s| format!("{}|{}|{}|{}", s.id, s.code, s.name, s.time_zone))
            }
            "direct" => {
                let live = reader.read_live(1, at(a, "at")).await?;
                let holder = format!("{:?}|{}", live.lock_kind, or_empty(live.lock_holder.as_ref()));
                let studio = flag(live.studio_holds(at(a, "at")));
                let current = live.on_air_line().map(|l| l.title.as_str());
                let last = format!("{holder}|{}|{studio}|{}", as_json(&live.lock_until_utc), or_empty(current));
                [entries(&live.lines), as_json(&live.profiles), as_json(&live.relays), last].join("\n")
            }
            "plan" => {
                let info = self.station_info().await?;
                let plan = reader.read_plan(&info, at(a, "at"), int(a, "hours").unwrap()).await?;
                let hours = lines(&plan.hours, |h| {
                    format!("{}|{}|{}", as_json(&h.hour_start_utc), flag(h.is_free), entries(&h.entries))
                });
                let titles = &plan.now_playing;
                let display = or_empty(titles.default_display.as_ref());
                format!("{hours}\n{}|{display}|{}", titles.title_format, as_json(&plan.free_hours))
            }
            "libre" => {
                let (hour, author) = (at(a, "hour"), Author::new("prog", None));
                let scheduling = SchedulingService::new(self.db().clone());
                let marked = scheduling.set_hour_free(1, hour, true, hour - TimeDelta::hours(1), author).await;
                removed(marked.unwrap().is_free)
            }
            "couverture" => {
                let coverage = SecoursCoverage::parse(text(a, "text"));
                let covers = ["Radio", "AUTRE", "X"].map(|code| flag(coverage.covers(code)));
                format!("{}|{}", flag(coverage.is_empty()), covers.join("|"))
            }
            "pret" => {
                let live = reader.read_live(1, noon()).await?;
                let code = text(a, "code").unwrap();
                let mut profiles = live.profiles;
                if let Some(change) = a.get("change") {
                    let mut first = serde_json::to_value(&profiles[0]).unwrap();
                    let change = change.as_object().unwrap().clone();
                    first.as_object_mut().unwrap().extend(change);
                    profiles[0] = dto::<EncoderProfileDto>(&first);
                }
                let house = a.get("house").map(|h| HouseIcecastOptions {
                    port: int(h, "port").unwrap(),
                    ..HouseIcecastOptions::new(text(h, "host").unwrap())
                });
                let r = SecoursReadiness::evaluate(code, &profiles, &live.relays, house.as_ref());
                let primary = select_primary(&profiles, &live.relays, code, house.as_ref());
                let (feed, name, problem) = (or_empty(r.feed_id), or_empty(r.feed_name.as_ref()), or_empty(r.problem.as_ref()));
                let ready = format!("{}|{}|{feed}|{name}|{problem}", r.station_code, r.mount);
                let (takes, feeds) = (flag(r.can_take_over()), flag(r.feeds(1)));
                let profile = primary.map(|p| as_json(&secours_profile(p))).unwrap_or_default();
                format!("{ready}|{takes}|{feeds}|{}\n{profile}", or_empty(primary.map(|p| p.id)))
            }
            "releve" => {
                let sample = IcecastStatusSample::parse(&a.to_string(), noon());
                let sources: Vec<&str> = sample.sources().iter().map(String::as_str).collect();
                let (reachable, radio) = (flag(sample.reachable()), flag(sample.has_source("radio")));
                format!("{reachable}|{}|{radio}|{}", sources.join(","), or_empty(sample.error()))
            }
            "codes" => AirFillSettings::parse_codes(a.as_str()).join("|"),
            "hors-antenne" => {
                let names = a.as_array().unwrap().iter();
                let off: Vec<_> = names.map(|n| flag(AirFillSettings::is_off_air_name(n.as_str()))).collect();
                off.join("|")
            }
            "niveau" => {
                let levels = a.as_array().unwrap().iter();
                let texts: Vec<_> = levels.map(|n| describe_level(n.as_f64().unwrap())).collect();
                texts.join("|")
            }
            "encodeur" => {
                let status = EncoderStatusDto {
                    name: "icecast".into(),
                    state: EncoderState::from_value(int(a, "state").unwrap()),
                    target: "cible".into(),
                    format: "MP3".into(),
                    connected_since_utc: None,
                    bytes_sent: 0,
                    reconnects: int(a, "reconnects").unwrap_or(0),
                    dropped_blocks: 0,
                    last_error: text(a, "lastError").map(Into::into),
                    last_metadata: None,
                    next_retry_utc: None,
                    current_kbps: None,
                    restarts: int(a, "restarts").unwrap_or(0),
                    stalled_seconds: a.get("stalledSeconds").and_then(Value::as_f64),
                };
                return Ok(StationEncoderRunner::problem(&status));
            }
            other => unreachable!("{other}"),
        }))
    }
}

fn clean(text: &str) -> String {
    static EXPORTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"exportedUtc="[^"]*""#).unwrap());
    static EDITED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" le \d\d/\d\d \\u00E0 \d\d:\d\d par").unwrap());
    let text = clean_now(text);
    let text = EDITED.replace_all(&text, " <maintenant> par");
    EXPORTED.replace_all(&text, "exportedUtc=<maintenant>").into_owned()
}

#[tokio::test]
async fn a_station_on_air_answers_and_writes_like_the_reference() {
    let expected = golden("playout.txt");
    let mut air = Air::new().await;
    let mut got = Vec::new();
    for (step, _) in expected.iter().filter(|(step, _)| !step.starts_with("table ")) {
        let (what, args) = step.split_once(' ').unwrap();
        let args: Value = serde_json::from_str(args).unwrap();
        let answer = air.run(what, &args).await.map_or_else(refusal, or_null);
        got.push((step.clone(), Some(clean(&answer))));
    }
    air.flush().await;
    got.extend(dump(air.db(), clean).await);
    air.writer.dispose().await;
    assert_golden(&expected, &got);
}
