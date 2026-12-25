//! Un scenario complet sur une base neuve : chaque service rend ce que rend le C#, et la base finit avec le meme contenu, table par table.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use radio_contracts::{BroadcastOutputUpsertDto, DateTime, ItemKind, LockHolderKind, MediaMoveUndoDto, json};
use radio_server_core::administration::{CategoryInfo, MediaAdminService, ScanRootInfo, StationAdminService, StationInfo, StationPatch};
use radio_server_core::airchecks::{AircheckS3Input, AircheckS3SettingsStore};
use radio_server_core::alerts::{AlertWebhookInput, AlertWebhookService, alert_events};
use radio_server_core::encoders::{
    EncoderProfileService, HouseIcecast, HouseIcecastOptions, NowPlayingDisplay, StereoToolStore, stereo_tool_settings,
};
use radio_server_core::{
    AirLockService, CartwallService, DeletedItems, DeletedItemsReport, DeletedItemsScheduler, DeletionAuthor, LockRequest, MediaCueService,
    MediaDeletionService, MediaLibraryService, Result,
};
use radio_server_data::{AlertSeverity, MediaItem, RadioDb, ServerSettingsStore};
use radio_server_encoders::{BoxFuture, NowPlayingOptions};
use regex::Regex;
use serde_json::Value;

use super::{flag, or_empty, or_null, refusal, text};
use crate::common::{TempDir, TestDatabase, assert_golden, dump, golden, secret_box_from};

const WEBHOOK: &str =
    "https://discord.com/api/webhooks/123456789012345678/aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3";

static MASKS: LazyLock<[(Regex, &str); 4]> = LazyLock::new(|| {
    let base64 = r"[A-Za-z0-9+/=\\]+";
    let hex = "[0-9A-Fa-f]";
    [
        (
            Regex::new(r"202[4-9]-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?Z?|\d\d:\d\d:\d\d UTC|202[4-9]\d{4}-\d{6}").unwrap(),
            "<date>",
        ),
        (Regex::new(&format!(r"v1\.{base64}\.{base64}\.{base64}")).unwrap(), "<chiffré>"),
        (Regex::new(r"\|\d{18}").unwrap(), "|<date>"),
        (
            Regex::new(&format!("{hex}{{8}}-{hex}{{4}}-{hex}{{4}}-{hex}{{4}}-{hex}{{12}}")).unwrap(),
            "<id>",
        ),
    ]
});

struct Scenario {
    base: TestDatabase,
    work: TempDir,
    undo: Option<MediaMoveUndoDto>,
}

fn int(a: &Value, key: &str) -> i32 {
    a.get(key).and_then(Value::as_i64).unwrap_or(0).try_into().unwrap()
}

fn number(a: &Value, key: &str) -> Option<i32> {
    a.get(key).and_then(Value::as_i64).map(|n| n.try_into().unwrap())
}

fn bool(a: &Value, key: &str) -> bool {
    a.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn owned(a: &Value, key: &str) -> Option<String> {
    text(a, key).map(str::to_owned)
}

fn texts(a: &Value, key: &str) -> Vec<String> {
    a[key].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect()
}

fn kind(a: &Value) -> ItemKind {
    ItemKind::from_value(int(a, "kind"))
}

/// Une demande de l'API, lue comme l'API la lit.
fn dto<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    json::WEB.from_str(&value.to_string()).unwrap()
}

fn as_json<T: serde::Serialize>(value: &T) -> String {
    json::WEB.to_string(value).unwrap()
}

fn station_line(s: &StationInfo) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}",
        s.id,
        s.code,
        s.name,
        s.time_zone,
        flag(s.is_enabled),
        s.media_count
    )
}

fn category_line(c: &CategoryInfo) -> String {
    let (color, parent) = (or_empty(c.color.as_ref()), or_empty(c.parent_id));
    format!(
        "{}|{}|{}|{}|{color}|{parent}|{}",
        c.id,
        c.code,
        c.name,
        c.kind.value(),
        c.item_count
    )
}

fn root_line(r: &ScanRootInfo) -> String {
    let (recursive, enabled) = (flag(r.recursive), flag(r.is_enabled));
    let (category, code) = (or_empty(r.default_category_id), or_empty(r.default_category_code.as_ref()));
    format!(
        "{}|{}|{recursive}|{enabled}|{}|{category}|{code}",
        r.id,
        r.path,
        r.default_kind.value()
    )
}

fn titles(o: &NowPlayingOptions) -> String {
    let kinds: Vec<_> = o.kinds.iter().map(ItemKind::to_string).collect();
    let (display, reset) = (or_empty(o.default_display.as_ref()), flag(o.reset_on_other_kinds));
    format!("{}|{display}|{}|{reset}", o.title_format, kinds.join(","))
}

/// Aucune heure n'est generee dans ce scenario.
struct NoHours;

impl DeletedItemsScheduler for NoHours {
    fn replace_deleted_items(&self, _: DeletedItems) -> BoxFuture<'_, Result<DeletedItemsReport>> {
        Box::pin(async { Ok(DeletedItemsReport::default()) })
    }
}

/// Chaque fichier d'un dossier et de ses sous-dossiers : chemin, droits, contenu.
fn files_of(directory: &Path) -> String {
    let mut folders = vec![directory.to_owned()];
    let mut files = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files.sort();
    let line = |f: &PathBuf| {
        let mode = std::fs::metadata(f).unwrap().permissions().mode() & 0o777;
        format!("{} {mode:o} : {}", f.display(), std::fs::read_to_string(f).unwrap())
    };
    files.iter().map(line).collect::<Vec<_>>().join("\n")
}

impl Scenario {
    fn db(&self) -> &RadioDb {
        &self.base.db
    }

    fn s3(&self) -> AircheckS3SettingsStore {
        AircheckS3SettingsStore::new(self.db(), Some(secret_box_from(&[0; 32])))
    }

    fn store(&self) -> StereoToolStore {
        StereoToolStore::new(&self.work.join("stereotool"), "RADIO")
    }

    async fn run(&mut self, what: &str, a: &Value) -> Result<Option<String>> {
        let db = self.base.db.clone();
        let stations = StationAdminService::new(&db);
        let admin = MediaAdminService::new(&db);
        let library = MediaLibraryService::new(&db);
        let encoders = EncoderProfileService::new(&db);
        let settings = ServerSettingsStore::new(&db);
        let station = number(a, "station").unwrap_or(1);
        let code = text(a, "code").unwrap_or_default();
        let name = text(a, "name");
        let id = int(a, "id");
        Ok(Some(match what {
            "station" => {
                let zone = text(a, "timeZone").or(Some("Europe/Paris"));
                let (created, is_new) = stations.create(code, name, zone, bool(a, "ifMissing")).await?;
                format!("{}|{}", station_line(&created), flag(is_new))
            }
            "station-modifiee" => station_line(
                &stations
                    .update(code, name, text(a, "timeZone").unwrap(), bool(a, "isEnabled"))
                    .await?,
            ),
            "station-retouchee" => {
                let patch = StationPatch {
                    name,
                    time_zone: text(a, "timeZone"),
                    is_enabled: a["isEnabled"].as_bool(),
                };
                station_line(&stations.patch(code, &patch).await?)
            }
            "station-supprimee" => station_line(&stations.delete(code).await?),
            "categorie" => category_line(&admin.create_category(station, code, name, kind(a), text(a, "color")).await?),
            "categorie-modifiee" => category_line(&admin.update_category(station, id, name, kind(a), text(a, "color")).await?),
            "categorie-supprimee" => flag(admin.delete_category(station, id).await?).to_owned(),
            "dossier" => as_json(&admin.create_folder(station, name, number(a, "parentId")).await?),
            "dossier-deplace" => as_json(&admin.move_folder(station, id, number(a, "parentId"), false).await?),
            "dossier-supprime" => flag(admin.delete_folder(station, id).await?).to_owned(),
            "racine" => {
                let media_root = text(a, "mediaRoot").map(PathBuf::from);
                let path = text(a, "path").unwrap();
                let recursive = bool(a, "recursive");
                let root = admin
                    .add_root(station, path, recursive, kind(a), text(a, "category"), media_root.as_deref())
                    .await?;
                root_line(&root)
            }
            "racine-station" => {
                let media_root = PathBuf::from(text(a, "mediaRoot").unwrap());
                match admin.ensure_station_root(station, code, &media_root).await? {
                    Ok(root) => root_line(&root),
                    Err(reason) => reason,
                }
            }
            "racine-active" => flag(admin.set_root_enabled(station, id, bool(a, "enabled")).await?).to_owned(),
            "element" => self.add_item(station, a).await,
            "reperes" => as_json(&MediaCueService::new(&db, None).save(id.into(), &dto(&a["manual"])).await?),
            "fiche" => as_json(&library.update(id.into(), &dto(&a["r"])).await?),
            "secondaire" => as_json(&library.set_secondary_category(station, &dto(a)).await?),
            "deplacer" => {
                let moved = library.move_items(station, &dto(a)).await?;
                self.undo = moved.undo.clone().or(self.undo.take());
                as_json(&moved)
            }
            "annuler" => as_json(&library.undo_move(station, self.undo.as_ref().unwrap()).await?),
            "ranger" => {
                let ids: Vec<i64> = a["ids"].as_array().unwrap().iter().filter_map(Value::as_i64).collect();
                let done = library
                    .assign_category(station, &ids, int(a, "categoryId"), bool(a, "alignKind"))
                    .await?;
                format!("{}|{}|{}", done.moved, done.kind_changed, done.secondary_removed)
            }
            "corbeille" => {
                let id = id.into();
                let (first, back, again) = (library.trash(id).await?, library.restore(id).await?, library.trash(id).await?);
                format!("{}|{}|{}", flag(first), flag(back), flag(again))
            }
            "page" => as_json(&library.page(station, &dto(a)).await?),
            "detail" => as_json(&library.detail(id.into()).await?),
            "historique" => as_json(&library.history(id.into(), 50).await?),
            "arbre" => as_json(&library.tree(station).await?),
            "cartwall" => {
                let layout = radio_automation::cartwall::CartwallLayout::from_json(&a.to_string())?;
                let service = CartwallService::new(&db);
                service.save(station, &layout, Some("studio")).await?;
                service.get(station).await?.to_json()
            }
            "alerte" => {
                let every = || alert_events::all().iter().map(|e| e.key.to_owned()).collect();
                let events = texts(a, "events").into_iter();
                let input = AlertWebhookInput {
                    name: name.unwrap().to_owned(),
                    url: owned(a, "url").map(|url| if url == "URL" { WEBHOOK.to_owned() } else { url }),
                    is_enabled: bool(a, "enabled"),
                    stations: texts(a, "stations"),
                    events: events.flat_map(|e| if e == "*" { every() } else { vec![e] }).collect(),
                    min_severity: AlertSeverity::from_value(int(a, "severity")),
                    group_seconds: int(a, "group"),
                };
                let (w, url_changed) = AlertWebhookService::new(&db).save(id, &input).await?;
                format!(
                    "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
                    w.id,
                    w.name,
                    w.masked_url,
                    flag(w.url_valid),
                    flag(w.is_enabled),
                    w.stations.join(","),
                    w.events.join(","),
                    w.min_severity,
                    w.group_seconds,
                    AlertWebhookService::audit_text(&w, url_changed, id == 0)
                )
            }
            "s3" => {
                let input = AircheckS3Input {
                    enabled: bool(a, "enabled"),
                    endpoint: owned(a, "endpoint"),
                    region: owned(a, "region"),
                    bucket: owned(a, "bucket"),
                    prefix: owned(a, "prefix"),
                    access_key: owned(a, "accessKey"),
                    secret_key: owned(a, "secretKey"),
                    path_style: bool(a, "pathStyle"),
                    local_keep_hours: int(a, "keep"),
                    max_upload_mbps: int(a, "mbps"),
                };
                let (saved, audit) = self.s3().save(&input).await?;
                format!("{saved}|{audit}")
            }
            "s3-lu" => match self.s3().load().await?.settings {
                None => return Ok(None),
                Some(s) => format!(
                    "{s}|{}|{}|{}|{}|{}|{}",
                    s.region,
                    s.access_key,
                    s.secret_key.len(),
                    flag(s.path_style),
                    s.local_keep_hours,
                    s.max_upload_mbps
                ),
            },
            "maison" => {
                let options = HouseIcecastOptions::from_config(|key| owned(a, key)).unwrap();
                let (outcome, profile) = HouseIcecast::new(&db, options).ensure_encoder(station, "RADIO", "Ma radio").await?;
                format!("{outcome:?}|{}", or_empty(profile.as_ref().map(as_json)))
            }
            "encodeur" => {
                let options: HashMap<String, String> = dto(&a["opts"]);
                let name = name.unwrap();
                let known = encoders.get(station).await?;
                let existing = known.iter().find(|p| p.name == name);
                let profile = EncoderProfileService::from_options(station, "Ma radio", name, &options, existing)?;
                as_json(&encoders.save(&profile).await?)
            }
            "sortie" => as_json(&encoders.save_output(station, &dto::<BroadcastOutputUpsertDto>(a)).await?),
            "relais" => return encoders.set_relay(station, name.unwrap(), text(a, "mount")).await,
            "relais-liste" => {
                let mut relays: Vec<_> = encoders.get_relays(station).await?.into_iter().collect();
                relays.sort();
                let relays: Vec<_> = relays.iter().map(|(id, mount)| format!("{id}={mount}")).collect();
                format!("{}|{}", relays.join(","), encoders.count_active_relays(station).await?)
            }
            "encodeur-actif" => flag(encoders.set_enabled(station, name.unwrap(), bool(a, "enabled")).await?).to_owned(),
            "encodeur-supprime" => flag(encoders.delete(station, name.unwrap()).await?).to_owned(),
            "encodeurs" => as_json(&encoders.get_server_encoders(station).await?),
            "titrage" => {
                let kinds = a["kinds"].as_array().unwrap().iter();
                let kinds: Vec<_> = kinds.map(|k| ItemKind::from_value(k.as_i64().unwrap() as i32)).collect();
                let display = NowPlayingDisplay {
                    title_format: text(a, "format").unwrap(),
                    default_display: text(a, "default"),
                    kinds: &kinds,
                    reset_on_other_kinds: bool(a, "reset"),
                };
                titles(&encoders.save_now_playing_display(station, "RADIO", &display).await?)
            }
            "titrage-lu" => titles(&encoders.get_now_playing(station, "RADIO").await?),
            "stereotool" => {
                let values = stereo_tool_settings::StereoToolValues {
                    command: text(a, "command"),
                    web_port: number(a, "webPort"),
                    delay_ms: number(a, "delayMs"),
                    low_latency: number(a, "lowLatency"),
                };
                stereo_tool_settings::enable(&settings, &self.store(), "RADIO", values).await?;
                let folders = std::fs::read_dir(self.work.join("stereotool/RADIO")).unwrap();
                let mut folders: Vec<_> = folders.map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
                folders.sort();
                folders.join(",")
            }
            "stereotool-niveau" => {
                let db = a["db"].as_f64().unwrap();
                stereo_tool_settings::set_output_gain(&settings, "RADIO", db).await?.to_string()
            }
            "stereotool-bypass" => {
                stereo_tool_settings::set_bypass(&settings, "RADIO", bool(a, "on")).await?;
                return Ok(None);
            }
            "stereotool-coupe" => {
                stereo_tool_settings::disable(&settings, "RADIO").await?;
                return Ok(None);
            }
            "preset" => {
                let content = text(a, "content").unwrap().as_bytes();
                let length = number(a, "length").map(i64::from);
                let (sts, check) = self.store().save_sts(content, name.unwrap(), text(a, "by"), length).await?;
                format!(
                    "{}|{}|{}",
                    as_json(&sts),
                    flag(check.looks_like_stereo_tool),
                    check.warnings.join(",")
                )
            }
            "preset-actif" => {
                let kept = self.store().history();
                as_json(&self.store().activate(&kept[int(a, "index") as usize].file_name)?)
            }
            "licence" => match text(a, "key") {
                None => flag(self.store().clear_licence()?).to_owned(),
                Some(key) => {
                    self.store().set_licence(key)?;
                    let info = self.store().licence_info();
                    let stored = std::fs::read_to_string(self.store().licence_path())?;
                    format!("{}|{}|{stored}", flag(info.registered), or_empty(info.suffix))
                }
            },
            "preset-fichiers" => files_of(self.store().station_directory()),
            "supprimer" => {
                let file = self.work.join("medias/RADIO/Vrac.mp3");
                std::fs::write(&file, "son")?;
                let author = DeletionAuthor {
                    user: "admin".into(),
                    remote: Some("127.0.0.1".into()),
                    from: Some("poste".into()),
                };
                let service = MediaDeletionService::new(&db, Arc::new(NoHours), [], None);
                let deleted = service.delete(station, &dto(a), &author).await?;
                format!("{}|{}", as_json(&deleted), flag(file.exists()))
            }
            "verrou" => {
                let request = LockRequest {
                    station_id: station,
                    holder_id: text(a, "holder").unwrap(),
                    holder_name: name.unwrap(),
                    kind: LockHolderKind::from_value(int(a, "kind")),
                    lease: Duration::from_secs(int(a, "seconds").try_into().unwrap()),
                    force: bool(a, "force"),
                };
                let done = AirLockService::new(&db).try_acquire(&request).await?;
                let (message, holder) = (or_empty(done.message), or_empty(done.lock.holder_name));
                format!(
                    "{}|{message}|{holder}|{}|{}",
                    flag(done.granted),
                    flag(done.lock.forced),
                    flag(done.token.is_some())
                )
            }
            other => panic!("etape inconnue : {other}"),
        }))
    }

    async fn add_item(&self, station_id: i32, a: &Value) -> String {
        let (title, artist) = (text(a, "title").unwrap(), text(a, "artist").unwrap());
        let mut row = MediaItem {
            station_id,
            title: title.into(),
            artist: artist.into(),
            category_id: number(a, "category"),
            kind: kind(a),
            duration_ms: int(a, "ms"),
            auto_cue_out_ms: number(a, "ms"),
            file_path: self.work.join(format!("medias/RADIO/{title}.mp3")).to_string_lossy().into_owned(),
            file_path_hash: format!("empreinte-{title}"),
            search_text: radio_server_data::normalize_search_text(&[Some(artist), Some(title)]),
            waveform_peaks: Some(vec![0; 8]),
            analyzed_at: Some(DateTime::local(2020, 1, 1, 0, 0, 0)),
            ..Default::default()
        };
        self.db().context().add(&mut row).await.unwrap();
        row.id.to_string()
    }

    /// Dates du jour, dossier de travail, textes chiffres et jetons : ce qui change d'une execution a l'autre.
    fn clean(&self, text: &str) -> String {
        let text = text.replace(&*self.work.path().to_string_lossy(), "RACINE");
        MASKS
            .iter()
            .fold(text, |text, (mask, name)| mask.replace_all(&text, *name).into_owned())
    }
}

/// L'ordre des identifiants rendus est celui ou la base lit les lignes : aucun n'est promis.
fn sort_ids(text: &str) -> String {
    static IDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(:\[)(\d+(?:,\d+)+)\]"#).unwrap());
    let sort = |found: &regex::Captures<'_>| {
        let mut ids: Vec<i64> = found[2].split(',').map(|n| n.parse().unwrap()).collect();
        ids.sort();
        let ids: Vec<_> = ids.iter().map(i64::to_string).collect();
        format!("{}{}]", &found[1], ids.join(","))
    };
    IDS.replace_all(text, sort).into_owned()
}

#[tokio::test]
async fn every_service_answers_and_writes_like_the_reference() {
    let expected = golden("scenario.txt");
    let mut scenario = Scenario {
        base: TestDatabase::new().await,
        work: TempDir::new("scenario"),
        undo: None,
    };
    for folder in ["medias/RADIO", "medias/ailleurs", "spots", "b", "ailleurs"] {
        std::fs::create_dir_all(scenario.work.join(folder)).unwrap();
    }
    let root = scenario.work.path().to_string_lossy().into_owned();
    let mut got = Vec::new();
    for (step, _) in expected.iter().filter(|(step, _)| !step.starts_with("table ")) {
        let (what, args) = step.split_once(' ').unwrap();
        let args: Value = serde_json::from_str(&args.replace("RACINE", &root)).unwrap();
        let answer = scenario.run(what, &args).await.map_or_else(refusal, or_null);
        got.push((step.clone(), Some(scenario.clean(&answer))));
    }
    got.extend(dump(scenario.db(), |row| scenario.clean(row)).await);
    let sorted = |lines: Vec<(String, Option<String>)>| lines.into_iter().map(|(k, v)| (k, v.map(|v| sort_ids(&v)))).collect::<Vec<_>>();
    assert_golden(&sorted(expected), &sorted(got));
}
