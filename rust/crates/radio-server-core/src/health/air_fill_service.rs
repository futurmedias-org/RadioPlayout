//! Porte de `Health/AirFillService.cs`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use radio_audio::TimeSpan;
use radio_automation::actions::ActionFailure;
use radio_automation::{DateTimeSpans, EntryStatus, EntryTiming, GapFill, GapFillRequest, GapFiller, Playlist, PlaylistEntry};
use radio_contracts::text::{eq_ignore_case, is_blank};
use radio_contracts::{ClockSlotKind, DateTime, ItemKind};
use radio_server_data::{Category, LogEntryRow, MediaItem, PickSource, RadioDb, ServerSettingsStore, Station, list, params};
use radio_server_encoders::UtcNow;
use tokio::runtime::Handle;
use tokio::sync::Mutex;

use crate::error::Result;
use crate::grid_time::floor_hour;
use crate::playlist_store::PlaylistStore;
use crate::scheduling::catalog::Candidate;
use crate::scheduling::gap_fill_planner::{FillPlan, FillSource, GapFillPlanner, RotationSnapshot};
use crate::scheduling::log_generator::block_slots;
use crate::scheduling::rotation_selector::describe_level;
use crate::scheduling::{DotnetRandom, SchedulingService, fmt};

#[derive(Clone)]
pub struct AirFillOptions {
    /// `--emergency-category` du lancement : l'emporte sur le reglage « emergencyCategory:<STATION> ».
    pub emergency_category_id: Option<i32>,
    /// Temps d'antenne maximal d'un bouche-trou ou d'un element de secours : jamais une emission longue.
    pub max_item_length: TimeSpan,
    /// Graine du tirage (tests) ; `None` = aleatoire. Chaque demande repart de la graine.
    pub seed: Option<i32>,
    /// Horloge de la reprise de secours.
    pub utc_now: UtcNow,
}

impl Default for AirFillOptions {
    fn default() -> Self {
        AirFillOptions {
            emergency_category_id: None,
            max_item_length: TimeSpan::from_secs(7 * 60),
            seed: None,
            utc_now: Arc::new(DateTime::utc_now),
        }
    }
}

/// Reglages des bouche-trous et du secours d'une station, tels qu'en base (codes de categorie) : lus a chaque demande, donc modifiables a chaud
/// (`radio-server station set`). Codes vides = valeur par defaut (courts : aucun ; longs : musique de l'heure).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AirFillSettings {
    pub short_codes: Vec<String>,
    pub long_codes: Vec<String>,
    pub emergency_code: Option<String>,
}

impl AirFillSettings {
    pub fn parse_codes(value: Option<&str>) -> Vec<String> {
        let mut codes: Vec<String> = Vec::new();
        for code in value.unwrap_or_default().split([',', ';']).map(str::trim).filter(|c| !c.is_empty()) {
            if !codes.iter().any(|c| eq_ignore_case(c, code)) {
                codes.push(code.to_owned());
            }
        }
        codes
    }

    pub async fn read(store: &ServerSettingsStore, station_code: &str) -> Result<Self> {
        let short = ServerSettingsStore::filler_short_key(station_code);
        let long = ServerSettingsStore::filler_long_key(station_code);
        let emergency = ServerSettingsStore::emergency_category_key(station_code);
        let values = store.get_many(&[&short, &long, &emergency]).await?;
        let get = |key: &str| values.get(key).map(String::as_str);
        Ok(AirFillSettings {
            short_codes: Self::parse_codes(get(&short)),
            long_codes: Self::parse_codes(get(&long)),
            emergency_code: get(&emergency).map(str::trim).filter(|e| !e.is_empty()).map(str::to_owned),
        })
    }

    /// Categorie hors antenne par convention mAirList : nom ou code qui commence par « > » (corbeille, archives) ou par « Z » suivi d'un separateur ou d'un second Z
    /// (« Z_HORS_DIFFUSION_COMBLAGE », « Z ARCHIVES », « ZZ… ») ; « Zouk » reste diffusable. Une telle categorie n'est jamais tiree par defaut, seulement si elle est
    /// configuree explicitement.
    pub fn is_off_air_name(name: Option<&str>) -> bool {
        let mut chars = name.unwrap_or_default().trim_start().chars();
        match chars.next() {
            Some('>') => true,
            Some('Z' | 'z') => chars.next().is_none_or(|c| !c.is_alphabetic() || matches!(c, 'Z' | 'z')),
            _ => false,
        }
    }

    pub fn is_off_air(category: &Category) -> bool {
        Self::is_off_air_name(Some(&category.name)) || Self::is_off_air_name(Some(&category.code))
    }

    /// Reglages des bouche-trous et du secours d'une station, en clair (station set / show, demarrage de run).
    pub async fn describe(db: &RadioDb, station: &Station, command_line_emergency: Option<&str>) -> Result<Vec<String>> {
        let settings = Self::read(&ServerSettingsStore::new(db), &station.code).await?;
        let categories = categories(db, station.id).await?;
        let show = |code: &str| match categories.iter().find(|c| eq_ignore_case(&c.code, code)) {
            Some(c) => format!("{} « {} »", c.code, c.name),
            None => format!("{code} (INCONNUE : ignoree)"),
        };
        let all = |codes: &[String], default: &str| match codes {
            [] => default.to_owned(),
            codes => codes.iter().map(|c| show(c)).collect::<Vec<_>>().join(", "),
        };
        let emergency = match (command_line_emergency, &settings.emergency_code) {
            (Some(code), _) => format!("{} (--emergency-category : l'emporte sur le reglage)", show(code)),
            (None, Some(code)) => show(code),
            (None, None) => "aucune categorie (defaut : longs, puis toute la musique)".to_owned(),
        };
        let code = &station.code;
        Ok(vec![
            format!(
                "courts (trou < 60 s) : {}  [{}]",
                all(&settings.short_codes, "aucun (defaut)"),
                ServerSettingsStore::filler_short_key(code)
            ),
            format!(
                "longs                : {}  [{}]",
                all(&settings.long_codes, "musique de l'heure (defaut)"),
                ServerSettingsStore::filler_long_key(code)
            ),
            format!(
                "secours              : {emergency}  [{}]",
                ServerSettingsStore::emergency_category_key(code)
            ),
            "regles               : musique seulement (sauf courts configures), 7 min au plus, rotation de la station, jamais « > » ni « Z_ » sauf configure"
                .to_owned(),
        ])
    }
}

/// Source des bouche-trous avant une heure fixe et de la reprise de secours apres un silence (complements ADR-0011 et ADR-0015 du 2026-09-29). A chaque demande :
/// reglages a chaud, rotation de la station (catalogue, historique, regles : ceux de la generation), playlist en memoire (lignes en attente exclues, passages
/// inscrits), puis [`GapFillPlanner`] sur des sources filtrees :
///
/// - courts (reste de moins de 60 s) : « filler.shortCategories » (defaut : aucune ; aucune nature « comblage » n'existe), tout element non virtuel de ces categories ;
/// - longs : « filler.longCategories », sinon la musique de l'heure (categories musicales des lignes Music du log de l'heure, sinon des creneaux de son horloge et de sa
///   sequence) ; puis la categorie de secours ; puis toute la musique ;
/// - secours : categorie de secours (--emergency-category, sinon « emergencyCategory »), puis les longs, puis toute la musique.
///
/// Hors categorie courte configuree, uniquement des elements Music ; jamais un element de plus de 7 min (emission), jamais une categorie « > » ou « Z_ » sauf configuree
/// explicitement ; la corbeille, les doublons et les fichiers manquants ne sont pas dans le catalogue.
pub struct AirFillService {
    station_id: i32,
    station_code: String,
    playlist: Arc<Playlist>,
    db: RadioDb,
    options: AirFillOptions,
    /// Une demande a la fois.
    gate: Mutex<Notices>,
}

/// Ce qui a deja ete dit au journal.
#[derive(Default)]
struct Notices {
    unknown: HashSet<String>,
    empty: Option<(String, DateTime)>,
}

struct Prepared {
    rotation: RotationSnapshot,
    short: Option<FillSource>,
    long: Option<FillSource>,
    emergency: Option<FillSource>,
    all_music: FillSource,
    previous: Option<Arc<Candidate>>,
}

impl AirFillService {
    pub fn new(station_id: i32, station_code: &str, playlist: Arc<Playlist>, db: &RadioDb, options: AirFillOptions) -> Self {
        AirFillService {
            station_id,
            station_code: station_code.to_owned(),
            playlist,
            db: db.clone(),
            options,
            gate: Mutex::default(),
        }
    }

    /// Pour [`AutomationEngine::set_gap_filler`](radio_automation::AutomationEngine::set_gap_filler), qui l'appelle sur un thread a part. A creer dans un runtime tokio.
    pub fn gap_filler(self: &Arc<Self>) -> GapFiller {
        let (service, runtime) = (Arc::clone(self), Handle::current());
        Arc::new(move |request: &GapFillRequest| runtime.block_on(service.pick_gap_filler(request)).map_err(ActionFailure::from))
    }

    /// La suite qui couvre le trou, ou `None` si rien n'est tirable.
    pub async fn pick_gap_filler(&self, request: &GapFillRequest) -> Result<Option<GapFill>> {
        let mut notices = self.gate.lock().await;
        let p = self
            .prepare(request.gap_start_utc, Some(request.hard_time_utc), &mut notices)
            .await?;
        let described = p.describe();
        let mut planner = self.planner(p.rotation);
        let mut short: Vec<FillSource> = p.short.into_iter().collect();
        let mut long = ordered([p.long, p.emergency, Some(p.all_music)]);
        let plan = planner.plan_gap(request.gap, request.gap_start_utc, &mut short, &mut long, p.previous, None);
        let gap = fmt(request.gap);
        if plan.items.is_empty() {
            tracing::warn!("Bouche-trou : rien de tirable pour un trou de {gap} ({described})");
            return Ok(None);
        }
        let entries = self.entries(&plan, "bouche-trou").await?;
        let source = plan.source_label();
        if !plan.covers {
            tracing::info!(
                "Bouche-trou partiel : {} pour un trou de {gap} ({source}) ; le moteur en redemandera",
                fmt(plan.total)
            );
        }
        log_relaxed(&plan, "Bouche-trou");
        Ok((!entries.is_empty()).then_some(GapFill {
            entries,
            source: Some(source),
        }))
    }

    /// Reprise de secours (playlist vide pendant un silence) : `count` elements en fin de playlist. Rend le nombre insere.
    pub async fn emergency_fill(&self, count: usize) -> Result<usize> {
        let mut notices = self.gate.lock().await;
        let now = (self.options.utc_now)();
        let p = self.prepare(now, None, &mut notices).await?;
        let described = p.describe();
        let mut planner = self.planner(p.rotation);
        let mut sources = ordered([p.emergency, p.long, Some(p.all_music)]);
        let plan = planner.plan_emergency(count, now, &mut sources, p.previous);
        if plan.items.is_empty() {
            // Une station sans musique reessaie sans fin : une ligne a chaque changement des sources, sinon une par heure.
            let hour = TimeSpan::from_secs(3600);
            let repeated = matches!(&notices.empty, Some((sources, at)) if *sources == described && now.since(*at) < hour);
            if !repeated {
                tracing::warn!("Secours : rien de tirable ({described})");
                notices.empty = Some((described, now));
            }
            return Ok(0);
        }
        notices.empty = None;
        let source = plan.source_label();
        let entries = self.entries(&plan, &format!("secours : {source}")).await?;
        let titles = entries.iter().take(5).map(|e| format!("« {} - {} »", e.artist, e.title));
        let (n, titles) = (entries.len(), titles.collect::<Vec<_>>().join(", "));
        self.playlist.append_range(entries);
        tracing::info!("Secours : {n} titre(s) de {source} ({titles})");
        log_relaxed(&plan, "Secours");
        Ok(n)
    }

    fn planner(&self, rotation: RotationSnapshot) -> GapFillPlanner {
        GapFillPlanner::new(rotation.history, rotation.rules)
            .with_category_rules(rotation.category_rules)
            .with_time_zone(rotation.time_zone)
            .with_rng(DotnetRandom::with_seed(self.options.seed))
    }

    // ------------------------------------------------------------------ preparation

    async fn prepare(&self, at_utc: DateTime, hard_utc: Option<DateTime>, notices: &mut Notices) -> Result<Prepared> {
        let settings = AirFillSettings::read(&ServerSettingsStore::new(&self.db), &self.station_code).await?;
        let tree = CategoryTree(categories(&self.db, self.station_id).await?);
        let mut rotation = SchedulingService::new(self.db.clone())
            .load_rotation(self.station_id, at_utc)
            .await?;

        // Playlist en memoire (plus fraiche que la base) : lignes en attente exclues, passages inscrits dans l'historique, element precedent.
        let mut pending = HashSet::new();
        let mut previous = None;
        let mut before_hard = true;
        for e in self.playlist.snapshot() {
            if hard_utc.is_some() && e.is_pending() && e.timing == EntryTiming::Hard && e.hard_start_utc() == hard_utc {
                before_hard = false;
            }
            let Some(id) = e.media_item_id else { continue };
            let candidate = rotation.catalog.by_id(id);
            let passed = if e.is_pending() {
                pending.insert(id);
                Some(e.scheduled_at_utc.unwrap_or(at_utc))
            } else {
                e.started_at_utc
            };
            if let (Some(candidate), Some(at)) = (candidate, passed) {
                rotation.history.record(candidate, at);
            }
            if before_hard && !matches!(e.status, EntryStatus::Skipped | EntryStatus::Error) {
                previous = candidate.cloned();
            }
        }

        let short_ids = self.resolve(&settings.short_codes, &tree, "filler.shortCategories", notices);
        let long_ids = self.resolve(&settings.long_codes, &tree, "filler.longCategories", notices);
        let hour_ids = match long_ids.is_empty() {
            true => self.hour_music_categories(&rotation, floor_hour(at_utc), &tree).await?,
            false => Vec::new(),
        };
        let emergency_id = match (self.options.emergency_category_id, &settings.emergency_code) {
            (Some(id), _) if tree.get(id).is_some() => Some(id),
            (_, Some(code)) => {
                let ids = self.resolve(std::slice::from_ref(code), &tree, "emergencyCategory", notices);
                ids.first().copied()
            }
            _ => None,
        };

        let limit = self.options.max_item_length.total_milliseconds();
        let everything = PickSource::default();
        let usable = |c: &&Arc<Candidate>| !pending.contains(&c.id) && c.air_length_ms > 0 && f64::from(c.air_length_ms) <= limit;
        let all: Vec<Arc<Candidate>> = rotation.catalog.matching(&everything).filter(usable).cloned().collect();
        let music = |c: &Candidate| c.kind == ItemKind::Music;
        let playable = |c: &Candidate| {
            !matches!(c.kind, ItemKind::Stream | ItemKind::Command | ItemKind::Hook) && !PlaylistEntry::is_url_path(Some(&c.file_path))
        };
        let build = |label: String, roots: &[i32], explicitly: bool, kind: &dyn Fn(&Candidate) -> bool| {
            if roots.is_empty() {
                return None;
            }
            let set = tree.descendants(roots);
            let explicit = if explicitly { roots } else { &[] };
            let own = all.iter().filter(|c| kind(c) && in_source(c, &set, explicit, &tree));
            Some(FillSource::new(label, own.cloned().collect()))
        };
        let long = match long_ids.is_empty() {
            true => {
                let label = format!("musique de l'heure : {}", tree.names(&hour_ids));
                build(label, &hour_ids, false, &music)
            }
            false => build(tree.label("catégorie", &long_ids), &long_ids, true, &music),
        };
        let emergency = emergency_id.and_then(|id| build(tree.label("catégorie de secours", &[id]), &[id], true, &music));
        let short = build(tree.label("catégorie", &short_ids), &short_ids, true, &playable);
        let on_air = |c: &&Arc<Candidate>| music(c) && c.category_id.is_none_or(|id| !tree.is_off_air(id, &[]));
        let all_music = FillSource::new("toute la musique", all.iter().filter(on_air).cloned().collect());
        Ok(Prepared {
            rotation,
            short,
            long,
            emergency,
            all_music,
            previous,
        })
    }

    /// Categories musicales de l'heure : celles des lignes Music du log principal de l'heure (et des lignes de la playlist venues de cette heure), sinon celles des
    /// creneaux de son horloge (source propre, sequence du creneau ou de la case de grille). Jamais une categorie d'une autre nature, ni hors antenne.
    async fn hour_music_categories(&self, rotation: &RotationSnapshot, hour_utc: DateTime, tree: &CategoryTree) -> Result<Vec<i32>> {
        let mut db = self.db.context();
        let logged = db.query::<LogEntryRow>().filter(
            "`StationId` = ? AND `MediaItemId` IS NOT NULL AND `Kind` = ? \
             AND `LogHourId` IN (SELECT `Id` FROM `LogHours` WHERE `LogListId` = 0 AND `HourStartUtc` = ?)",
            params![self.station_id, ItemKind::Music, hour_utc],
        );
        let mut played = logged.columns::<i64>("`MediaItemId`").await?;
        let of_hour = |e: &PlaylistEntry| e.log_hour_utc == Some(hour_utc) && e.kind == ItemKind::Music;
        played.extend(
            self.playlist
                .snapshot()
                .iter()
                .filter(|e| of_hour(e))
                .filter_map(|e| e.media_item_id),
        );
        let category = |id: &i64| rotation.catalog.by_id(*id).and_then(|c| c.category_id);
        let mut found: HashSet<i32> = played.iter().filter_map(category).collect();
        if let Some(clock) = rotation.hour_clock.as_ref().filter(|_| found.is_empty()) {
            for slot in &clock.slots {
                if !matches!(slot.kind, ClockSlotKind::Pick | ClockSlotKind::Fill | ClockSlotKind::Template) {
                    continue;
                }
                found.extend(slot.source.category_id);
                let template = match slot.music_template_id {
                    Some(id) => rotation.templates.get(&id),
                    None if slot.kind == ClockSlotKind::Template || slot.source.is_empty() => rotation.hour_template.as_ref(),
                    None => None,
                };
                if let Some(template) = template {
                    found.extend(block_slots(template, slot.block).iter().filter_map(|s| s.source.category_id));
                }
            }
        }
        let musical = |id: &i32| tree.get(*id).is_some_and(|c| c.kind == ItemKind::Music) && !tree.is_off_air(*id, &[]);
        let mut ids: Vec<i32> = found.into_iter().filter(musical).collect();
        ids.sort_unstable();
        Ok(ids)
    }

    /// Codes configures -> identifiants (casse indifferente) ; un code inconnu est signale une fois et ignore.
    fn resolve(&self, codes: &[String], tree: &CategoryTree, key: &str, notices: &mut Notices) -> Vec<i32> {
        let mut ids = Vec::new();
        for code in codes {
            match tree.by_code(code) {
                Some(c) if ids.contains(&c.id) => {}
                Some(c) => ids.push(c.id),
                None if notices.unknown.insert(format!("{key}={}", code.to_lowercase())) => {
                    let station = &self.station_code;
                    tracing::warn!("Reglage {key}:{station} : categorie « {code} » inconnue, ignoree");
                }
                None => {}
            }
        }
        ids
    }

    /// Elements de playlist des candidats retenus, dans l'ordre (fiches relues : marqueurs, gain et fondus a jour).
    async fn entries(&self, plan: &FillPlan, note: &str) -> Result<Vec<PlaylistEntry>> {
        let ids = list(plan.items.iter().map(|i| i.item.id));
        let mut db = self.db.context();
        let items = db.query::<MediaItem>().filter(
            "`Id` IN ? AND `StationId` = ? AND NOT `IsMissing` AND `IsEnabled`",
            params![ids, self.station_id],
        );
        let items: HashMap<i64, MediaItem> = items.to_list().await?.into_iter().map(|m| (m.id, m)).collect();
        let entry = |item: &MediaItem| PlaylistEntry {
            note: Some(note.to_owned()),
            ..PlaylistStore::from_media(item, EntryTiming::Normal, None)
        };
        Ok(plan.items.iter().filter_map(|i| items.get(&i.item.id)).map(entry).collect())
    }
}

impl Prepared {
    fn describe(&self) -> String {
        let sources = [
            self.short.as_ref(),
            self.long.as_ref(),
            self.emergency.as_ref(),
            Some(&self.all_music),
        ];
        let one = |s: &FillSource| format!("{} : {} candidat(s)", s.label(), s.candidates().len());
        sources.into_iter().flatten().map(one).collect::<Vec<_>>().join(" ; ")
    }
}

/// Un titre est dans une source par sa categorie principale, ou par une categorie secondaire a condition que sa categorie principale ne soit pas hors antenne : un titre
/// range a l'ecart n'en ressort pas parce qu'il a ete ajoute ailleurs, sauf si sa categorie principale est elle-meme choisie explicitement.
fn in_source(c: &Candidate, set: &HashSet<i32>, explicit: &[i32], tree: &CategoryTree) -> bool {
    let Some(own) = c.category_id else { return false };
    if tree.is_off_air(own, explicit) {
        return false;
    }
    let secondary = |id: &i32| set.contains(id) && !tree.is_off_air(*id, explicit);
    set.contains(&own) || c.secondary_category_ids.iter().any(secondary)
}

/// Une meme liste de candidats (longs = secours, par exemple) n'est tentee qu'une fois.
fn ordered(sources: [Option<FillSource>; 3]) -> Vec<FillSource> {
    let ids = |s: &FillSource| s.candidates().iter().map(|c| c.id).collect::<Vec<_>>();
    let mut kept: Vec<FillSource> = Vec::new();
    for source in sources.into_iter().flatten() {
        if !kept.iter().any(|k| ids(k) == ids(&source)) {
            kept.push(source);
        }
    }
    kept
}

fn log_relaxed(plan: &FillPlan, what: &str) {
    for i in plan.items.iter().filter(|i| i.relax_level > 0) {
        tracing::warn!(
            "{what} : {} tiré avec {} ({})",
            i.item.name(),
            describe_level(i.relax_level),
            i.violations.as_deref().unwrap_or("aucune règle enfreinte")
        );
    }
}

async fn categories(db: &RadioDb, station_id: i32) -> Result<Vec<Category>> {
    let mut db = db.context();
    let own = db.query::<Category>().filter("`StationId` = ?", params![station_id]);
    Ok(own.order_by("`Id`").to_list().await?)
}

/// Categories d'une station : codes, sous-categories, remontee vers les parents (hors antenne, configuration explicite).
struct CategoryTree(Vec<Category>);

impl CategoryTree {
    fn get(&self, id: i32) -> Option<&Category> {
        self.0.iter().find(|c| c.id == id)
    }

    fn by_code(&self, code: &str) -> Option<&Category> {
        let exact = self.0.iter().find(|c| c.code == code);
        exact.or_else(|| self.0.iter().find(|c| eq_ignore_case(&c.code, code)))
    }

    fn descendants(&self, roots: &[i32]) -> HashSet<i32> {
        let mut set = HashSet::new();
        let mut stack = roots.to_vec();
        while let Some(id) = stack.pop() {
            if set.insert(id) {
                stack.extend(self.0.iter().filter(|c| c.parent_id == Some(id)).map(|c| c.id));
            }
        }
        set
    }

    /// Hors antenne : la categorie ou un parent porte un nom « > » / « Z_ », sauf si l'un d'eux est configure explicitement.
    fn is_off_air(&self, id: i32, explicit: &[i32]) -> bool {
        let mut off_air = false;
        let mut seen = HashSet::new();
        let mut current = Some(id);
        while let Some(category) = current.filter(|id| seen.insert(*id)).and_then(|id| self.get(id)) {
            if explicit.contains(&category.id) {
                return false;
            }
            off_air |= AirFillSettings::is_off_air(category);
            current = category.parent_id;
        }
        off_air
    }

    fn label(&self, what: &str, ids: &[i32]) -> String {
        let what = if ids.len() > 1 {
            what.replace("catégorie", "catégories")
        } else {
            what.to_owned()
        };
        format!("{what} {}", self.names(ids))
    }

    fn names(&self, ids: &[i32]) -> String {
        let name = |id: &i32| match self.get(*id) {
            Some(c) if is_blank(Some(&c.name)) => c.code.clone(),
            Some(c) => c.name.trim().to_owned(),
            None => format!("n° {id}"),
        };
        let names: Vec<String> = ids.iter().take(4).map(name).collect();
        let more = if ids.len() > 4 { " / …" } else { "" };
        names.join(" / ") + more
    }
}
