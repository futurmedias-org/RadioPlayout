//! Porte de `Migration/MairListImporter.cs`.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;
use std::time::Instant;

use chrono::{Local, LocalResult, NaiveDate, TimeZone as _};
use futures_util::StreamExt;
use indexmap::IndexMap;
use radio_automation::actions::{ActionList, EventSchedule, PlayoutAction};
use radio_automation::{EntryTiming, PlaylistEntry};
use radio_contracts::text::{eq_ignore_case, is_blank, parse_int, truncate, upper};
use radio_contracts::{
    AdCampaignDto, AdCampaignSlotDto, CategoryRuleDto, ClockDto, ClockSlotDto, ClockSlotKind, DateTime, DateTimeKind, EventDto,
    GridAssignmentDto, InsertPosition, ItemKind, LogListDto, MusicTemplateDto, MusicTemplateSlotDto, PickSourceDto, RotationRulesDto,
    TimeZone, week_masks,
};
use radio_server_data::{
    AsRunEntry, Category, MediaItem, MediaItemCategory, RadioDb, ScanRoot, Station, SyncBatch, Tracked, hash_path, list,
    normalize_search_text, params,
};
use regex::Regex;
use roxmltree::Node;

use super::{
    MairListFolderDecision, MairListImportOptions, MairListImportReport, MairListMapping, MairListSnapshot, MairListSource, MlAttribute,
    MlCue, MlFolder, MlItem, MlPlayLog, MlRestriction, MlTemplate, parse_long, parse_xml, slug,
};
use crate::actions::EventService;
use crate::error::{CoreError, Result};
use crate::grid_time::find_time_zone;
use crate::media_library_service::drop_incompatible_secondary;
use crate::scheduling::SchedulingService;
use crate::scheduling::log_generator::HOUR_MS;
use crate::support::modified_utc;

/// Fiches ecrites d'un coup, et fiches dont le compteur se met a jour d'un coup.
const ITEM_BATCH: usize = 500;
const AS_RUN_BATCH: usize = 2000;
/// Longueur d'un code de categorie, d'horloge ou de sequence.
const CODE_LENGTH: usize = 32;

/// Migration d'une base mAirList vers le schema Radio (ADR-0032) : dossiers → categories (arbre conserve), items → mediatheque (chemins re-bases, marqueurs, attributs,
/// masque 168 h, gain), reglages → regles de rotation et surcharges par categorie, modeles musicaux → sequences, modeles d'heure → horloges, affectations → grille,
/// sous-playlists → listes d'ecran + evenements d'insertion, campagnes → campagnes, playlistlog → as-run et compteurs. Idempotent : relancer met a jour au lieu de
/// doubler. Tout ce qui ne se traduit pas est ecrit dans le rapport, jamais perdu en silence.
pub struct MairListImporter {
    db: RadioDb,
}

/// Etat d'une passe.
struct Run<'a> {
    db: &'a RadioDb,
    s: &'a MairListSnapshot,
    o: &'a MairListImportOptions,
    r: MairListImportReport,
    tz: TimeZone,
    mapping: MairListMapping,
    decisions: IndexMap<i64, MairListFolderDecision>,
    rotation: Vec<i64>,
    folders: HashMap<i64, &'a MlFolder>,
    items: HashMap<i64, &'a MlItem>,
    folders_by_item: HashMap<i64, Vec<i64>>,
    category_by_folder: HashMap<i64, i32>,
    kind_by_folder: HashMap<i64, ItemKind>,
    root_by_storage: HashMap<i64, String>,
    media_by_item: HashMap<i64, i64>,
    list_by_subplaylist: HashMap<i64, i32>,
    sequence_by_template: HashMap<i64, i32>,
    clock_by_template: HashMap<i64, i32>,
}

impl MairListImporter {
    pub fn new(db: &RadioDb) -> Self {
        MairListImporter { db: db.clone() }
    }

    pub async fn import(&self, source: &dyn MairListSource, options: &MairListImportOptions) -> Result<MairListImportReport> {
        // Synchronisation des postes (ADR-0048) : la migration entiere incremente une seule fois chaque domaine.
        SyncBatch::run(&self.db, self.import_all(source, options)).await
    }

    async fn import_all(&self, source: &dyn MairListSource, options: &MairListImportOptions) -> Result<MairListImportReport> {
        let started = Instant::now();
        let snapshot = source.load().await?;
        let station = self
            .db
            .context()
            .query::<Station>()
            .filter("`Id` = ?", params![options.station_id])
            .first()
            .await?;
        let station = station.ok_or_else(|| CoreError::argument(format!("Station #{} inconnue", options.station_id)))?;
        let mapping = options.mapping.clone().unwrap_or_default();
        let mut folders_by_item: HashMap<i64, Vec<i64>> = HashMap::new();
        for link in &snapshot.item_folders {
            folders_by_item.entry(link.item).or_default().push(link.folder);
        }
        for folders in folders_by_item.values_mut() {
            folders.sort_unstable();
        }
        let mut run = Run {
            db: &self.db,
            o: options,
            r: MairListImportReport {
                dry_run: options.dry_run,
                ..Default::default()
            },
            tz: find_time_zone(Some(&station.time_zone)),
            decisions: mapping.resolve_folders(&snapshot.folders),
            rotation: mapping.rotation_ranks(&snapshot),
            mapping,
            folders: snapshot.folders.iter().map(|f| (f.idx, f)).collect(),
            items: snapshot.items.iter().map(|i| (i.idx, i)).collect(),
            folders_by_item,
            category_by_folder: HashMap::new(),
            kind_by_folder: HashMap::new(),
            root_by_storage: HashMap::new(),
            media_by_item: HashMap::new(),
            list_by_subplaylist: HashMap::new(),
            sequence_by_template: HashMap::new(),
            clock_by_template: HashMap::new(),
            s: &snapshot,
        };
        run.map_storages();
        run.describe_mapping();
        run.import_categories().await?;
        run.import_scan_roots().await?;
        run.import_items().await?;
        if options.dry_run {
            run.r.warnings.push(
                "Simulation : regles, listes, sequences, horloges, grille, campagnes et as-run ne sont pas evalues (ils dependent des identifiants crees)."
                    .to_owned(),
            );
        } else {
            let scheduling = SchedulingService::new(self.db.clone());
            run.import_rules(&scheduling).await?;
            run.import_lists(&scheduling).await?;
            run.import_sequences(&scheduling).await?;
            run.import_clocks_and_grid(&scheduling).await?;
            run.import_campaigns(&scheduling).await?;
            if options.import_as_run {
                run.import_as_run(source).await?;
            }
        }
        let mut report = run.r;
        report.elapsed = started.elapsed();
        tracing::info!("{report}");
        Ok(report)
    }
}

fn combine(root: &str, relative: &str) -> String {
    let root = root.replace('\\', "/");
    let root = root.trim_end_matches('/');
    if relative.is_empty() {
        root.to_owned()
    } else {
        format!("{root}/{}", relative.replace('\\', "/").trim_matches('/'))
    }
}

/// `Path.GetFileName` : ce qui suit la derniere barre oblique.
fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

/// Ce qui suit `prefix` et une barre inverse, casse ignoree.
fn below<'p>(path: &'p str, prefix: &str) -> Option<&'p str> {
    let at = path.char_indices().nth(prefix.chars().count()).map(|(at, _)| at)?;
    path[at..].strip_prefix('\\').filter(|_| eq_ignore_case(&path[..at], prefix))
}

/// `(int)Math.Round(secondes * 1000)`.
fn to_ms(seconds: f64) -> i32 {
    (seconds * 1000.0).round_ties_even() as i32
}

/// `double.TryParse` : espaces autour, point decimal, exposant.
fn parse_number(text: &str) -> Option<f64> {
    text.trim().parse().ok()
}

fn text_of(node: Node<'_, '_>) -> String {
    node.descendants().filter(Node::is_text).filter_map(|t| t.text()).collect()
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|c| c.has_tag_name(name))
}

fn category_source(category_id: i32) -> PickSourceDto {
    PickSourceDto {
        category_id: Some(category_id),
        ..Default::default()
    }
}

/// Lignes qui ne designent pas un fichier (`PlaylistEntryKinds`), jamais verifiees sur disque.
fn is_virtual(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Command | ItemKind::Stream | ItemKind::Hook)
}

fn kind_for_type(mair_list_type: &str) -> ItemKind {
    match mair_list_type {
        "Music" => ItemKind::Music,
        "Jingle" => ItemKind::Jingle,
        "StationID" => ItemKind::Id,
        "Voice" => ItemKind::Voicetrack,
        "Bed" => ItemKind::Bed,
        "Advertising" | "Promo" => ItemKind::Ad,
        "Stream" => ItemKind::Stream,
        "Command" => ItemKind::Command,
        _ => ItemKind::Other, // Sound, Custom1, Show, Break, Container, Package
    }
}

fn color_for(kind: ItemKind) -> &'static str {
    const COLORS: [&str; 12] = [
        "#4A90E2", "#E8A33D", "#F59E0B", "#38B2AC", "#E74C3C", "#6C5CE7", "#2ECC71", "#6B7280", "#D95F8B", "#7A8A99", "#A06BE0", "#9CA3AF",
    ];
    COLORS[usize::try_from(kind.value()).unwrap_or(0).min(COLORS.len() - 1)]
}

impl<'a> Run<'a> {
    fn station_id(&self) -> i32 {
        self.o.station_id
    }

    fn depth(&self, folder: &MlFolder) -> usize {
        let parent = |f: &MlFolder| self.folders.get(&f.parent?).copied();
        std::iter::successors(parent(folder), |f| parent(f)).take(32).count()
    }

    // ------------------------------------------------------------------ chemins

    /// Prefixe des stockages : donne (--prefix), sinon le dossier commun a tous les stockages de la base (« Z:\medias\Musique » et « Z:\medias\Pub » → « Z:\medias »),
    /// remplace par la racine locale.
    fn map_storages(&mut self) {
        let given = self.o.source_prefix.as_deref().filter(|p| !is_blank(Some(p)));
        let prefix = given.map_or_else(|| MairListMapping::common_storage_prefix(&self.s.storages), str::to_owned);
        let prefix = prefix.replace('/', "\\");
        let prefix = prefix.trim_end_matches('\\');
        self.r.mapping.push(format!(
            "préfixe des stockages mAirList : « {} »{} → {}",
            if prefix.is_empty() { "(aucun)" } else { prefix },
            if given.is_none() {
                " (déduit, --prefix pour l'imposer)"
            } else {
                ""
            },
            self.o.media_root
        ));
        for storage in &self.s.storages {
            let location = storage.default_location.replace('/', "\\");
            let location = location.trim_end_matches('\\');
            let as_path = location.replace('\\', "/");
            let relative = if prefix.is_empty() {
                file_name(&as_path)
            } else if eq_ignore_case(location, prefix) {
                ""
            } else {
                below(location, prefix).unwrap_or_else(|| file_name(&as_path))
            };
            self.root_by_storage.insert(storage.idx, combine(&self.o.media_root, relative));
        }
    }

    /// Correspondance appliquee, pour le rapport (simulation surtout) : familles des dossiers et stockages, rotation, listes d'ecran.
    fn describe_mapping(&mut self) {
        let mut lines = Vec::new();
        let mut unknown = Vec::new();
        let mut decisions: Vec<_> = self.decisions.values().collect();
        decisions.sort_by_key(|d| (self.depth(&d.folder), d.folder.idx));
        for d in decisions {
            let parent = d.folder.parent.filter(|p| self.folders.contains_key(p));
            // Les sous-dossiers qui heritent simplement de leur parent ne sont pas detailles.
            if parent.and_then(|p| self.decisions.get(&p)).is_some_and(|p| p.kind == d.kind) {
                continue;
            }
            let (idx, name) = (d.folder.idx, d.folder.name.trim());
            lines.push(format!("dossier #{idx} « {name} » → {} ({})", d.kind, d.reason));
            if d.kind == ItemKind::Other && parent.is_none() {
                unknown.push(format!(
                    "dossier racine « {name} » (#{idx}) sans famille reconnue : Other (à imposer dans le fichier de correspondance, folders)"
                ));
            }
        }
        for storage in &self.s.storages {
            let (root, kind) = (&self.root_by_storage[&storage.idx], self.mapping.storage_kind(storage));
            lines.push(format!("stockage « {} » → racine de scan {root} ({kind})", storage.name));
        }
        let name = |idx: &i64| match self.folders.get(idx) {
            Some(f) => format!("« {} »", f.name.trim()),
            None => format!("#{idx}"),
        };
        let rotation: Vec<String> = self.rotation.iter().map(name).collect();
        lines.push(if rotation.is_empty() {
            "dossiers de rotation : aucun (le dossier le plus précis fait foi)".to_owned()
        } else {
            let origin = if self.mapping.rotation_folders.is_empty() {
                "tirés par les modèles"
            } else {
                "imposés"
            };
            format!("dossiers de rotation ({origin}) : {}", rotation.join(", "))
        });
        let mut screens: Vec<_> = self.s.subplaylists.iter().collect();
        screens.sort_by_key(|s| s.idx);
        for screen in screens {
            let (code, minute, forced) = self.mapping.screen_for(screen);
            let minute = minute.map_or_else(
                || ", sans minute d'insertion".to_owned(),
                |minute| format!(", insérée à H+{minute:02}"),
            );
            let forced = if forced { " (imposé)" } else { "" };
            lines.push(format!("sous-playlist « {} » → liste {code}{minute}{forced}", screen.name.trim()));
        }
        self.r.mapping.append(&mut lines);
        for warning in unknown {
            self.r.warn(warning);
        }
    }

    // ------------------------------------------------------------------ categories (dossiers)

    async fn import_categories(&mut self) -> Result<()> {
        let mut db = self.db.context();
        let existing = db
            .query::<Category>()
            .filter("`StationId` = ?", params![self.station_id()])
            .tracked_list()
            .await?;
        let mut existing: HashMap<String, Tracked<Category>> = existing.into_iter().map(|c| (upper(&c.code), c)).collect();
        // Codes donnes dans cette passe.
        let mut taken = HashSet::new();
        // Parents d'abord : on parcourt par profondeur.
        let mut ordered: Vec<&MlFolder> = self.s.folders.iter().collect();
        ordered.sort_by_key(|f| (self.depth(f), f.idx));
        for f in ordered {
            // Famille : imposee par la correspondance, sinon deduite des noms.
            let kind = self.decisions.get(&f.idx).map_or(ItemKind::Other, |d| d.kind);
            self.kind_by_folder.insert(f.idx, kind);
            // Code unique : un code deja pris par un autre dossier de cette passe, ou par une categorie existante d'une autre famille, recoit un suffixe.
            let base = slug(&f.name, CODE_LENGTH);
            let mut code = base.clone();
            let mut n = 2;
            while taken.contains(&code) || existing.get(&code).is_some_and(|c| c.kind != kind) {
                code = format!("{}_{n}", truncate(&base, 28));
                n += 1;
            }
            let parent_id = f.parent.and_then(|p| self.category_by_folder.get(&p)).copied();
            let fill = |c: &mut Category| {
                f.name.trim().clone_into(&mut c.name);
                c.kind = kind;
                c.parent_id = parent_id;
                c.color.get_or_insert_with(|| color_for(kind).to_owned());
                c.sort_order = f.idx.min(i32::MAX.into()) as i32;
            };
            let id = if let Some(mut known) = existing.remove(&code) {
                self.r.add("categories mises a jour", 1);
                if !self.o.dry_run {
                    fill(&mut known);
                    db.update(&mut known).await?;
                }
                known.id
            } else {
                self.r.add("categories creees", 1);
                let mut new = Category {
                    station_id: self.station_id(),
                    code: code.clone(),
                    ..Default::default()
                };
                if !self.o.dry_run {
                    fill(&mut new);
                    db.add(&mut new).await?;
                }
                new.id
            };
            taken.insert(code);
            let id = if self.o.dry_run { -(f.idx as i32) } else { id };
            self.category_by_folder.insert(f.idx, id);
        }
        Ok(())
    }

    // ------------------------------------------------------------------ racines de scan (stockages)

    async fn import_scan_roots(&mut self) -> Result<()> {
        if self.o.dry_run {
            self.r.add("racines de scan", self.s.storages.len() as i32);
            return Ok(());
        }
        let mut db = self.db.context();
        for storage in &self.s.storages {
            let path = &self.root_by_storage[&storage.idx];
            let kind = self.mapping.storage_kind(storage);
            let known = db
                .query::<ScanRoot>()
                .filter("`StationId` = ? AND `Path` = ?", params![self.o.station_id, path.clone()])
                .tracked_first()
                .await?;
            if let Some(mut root) = known {
                root.default_kind = kind;
                db.update(&mut root).await?;
            } else {
                let mut root = ScanRoot {
                    station_id: self.o.station_id,
                    path: path.clone(),
                    recursive: true,
                    watch: false,
                    default_kind: kind,
                    ..Default::default()
                };
                db.add(&mut root).await?;
                self.r.add("racines de scan", 1);
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------ elements

    /// Categorie principale d'un element range dans plusieurs dossiers : le dossier de rotation le plus prioritaire (imposes par la correspondance, sinon tires par les
    /// modeles musicaux et d'heure, dans leur ordre), sinon le plus precis (le plus profond : SWEEPERS plutot que son parent JINGLES), corbeilles en dernier.
    fn primary_folder(&self, item: i64) -> Option<i64> {
        let rank = |f: &i64| {
            let folder = self.folders.get(f);
            (
                self.rotation.iter().position(|r| r == f).unwrap_or(usize::MAX),
                folder.is_some_and(|folder| MairListMapping::is_trash(&folder.name)),
                std::cmp::Reverse(folder.map_or(0, |folder| self.depth(folder))),
                *f,
            )
        };
        self.folders_by_item.get(&item)?.iter().copied().min_by_key(rank)
    }

    /// Chemin d'un element, et une note quand il ne peut pas etre repris tel quel. Sans chemin, la note dit pourquoi.
    fn path_for(&self, item: &MlItem, kind: ItemKind) -> (Option<String>, Option<String>) {
        static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)[a-z]+://[^<"\s]+"#).expect("motif"));
        let xml = item.xml_data.as_deref().unwrap_or_default();
        match kind {
            ItemKind::Command => {
                let page = parse_xml(xml);
                let script = page
                    .as_ref()
                    .and_then(|p| p.descendants().find(|n| n.has_tag_name("Filename")).map(text_of));
                let name = script.unwrap_or_else(|| item.title.clone());
                let command = format!(
                    "{}Log level=Warning message=\"Commande mAirList à convertir : {}\"",
                    PlaylistEntry::COMMAND_SCHEME,
                    file_name(&name)
                );
                let note = "script mAirList (.mls) non convertible : commande désactivée, à recréer en actions";
                (Some(command), Some(note.to_owned()))
            }
            ItemKind::Stream => match URL.find(xml) {
                Some(url) => (Some(url.as_str().to_owned()), None),
                None => {
                    let place = format!("http://a-renseigner.invalid/{}", slug(&item.title, 48).to_lowercase());
                    let note = "URL du flux absente de la base mAirList : flux désactivé, URL à renseigner";
                    (Some(place), Some(note.to_owned()))
                }
            },
            _ => {
                let file = item.filename.as_deref().filter(|f| !is_blank(Some(f)));
                let (Some(storage), Some(file)) = (item.storage, file) else {
                    return (None, None);
                };
                match self.root_by_storage.get(&storage) {
                    Some(root) => (Some(combine(root, file)), None),
                    None => (None, Some(format!("stockage #{storage} inconnu"))),
                }
            }
        }
    }

    async fn import_items(&mut self) -> Result<()> {
        let mut details: HashMap<i64, Details<'a>> = HashMap::new();
        for cue in &self.s.cues {
            details.entry(cue.item).or_default().cues.push(cue);
        }
        for attribute in &self.s.attributes {
            details.entry(attribute.item).or_default().attributes.push(attribute);
        }
        for restriction in &self.s.restrictions {
            details.entry(restriction.item).or_default().restriction.get_or_insert(restriction);
        }
        let mut db = self.db.context();
        let mut existing: HashMap<String, i64> = HashMap::new();
        if !self.o.dry_run {
            let known = db.query::<MediaItem>().filter("`StationId` = ?", params![self.station_id()]);
            existing.extend(known.columns::<(String, i64)>("`FilePathHash`, `Id`").await?);
        }
        let mut multi = 0;
        let mut seen: HashMap<String, i64> = HashMap::new();
        let mut duplicates = Vec::new();
        let mut batch: Vec<Incoming<'a>> = Vec::new();
        for item in &self.s.items {
            let mut kind = kind_for_type(&item.kind);
            let (path, note) = self.path_for(item, kind);
            let Some(path) = path else {
                let why = note.as_deref().unwrap_or("sans fichier");
                self.r
                    .warn(format!("item #{} « {} » ({}) : {why} : ignoré", item.idx, item.title, item.kind));
                self.r.add("elements ignores", 1);
                continue;
            };
            let folders = self.folders_by_item.get(&item.idx).map(Vec::as_slice).unwrap_or_default();
            if folders.len() > 1 {
                multi += 1;
                if multi <= 20 {
                    let name = |f: &i64| self.folders.get(f).map_or_else(|| f.to_string(), |folder| folder.name.clone());
                    let names: Vec<String> = folders.iter().map(name).collect();
                    self.r.warn(format!(
                        "item #{} « {} » dans {} dossiers ({}) : le premier dossier de rotation fait foi (les autres peuvent s'ajouter depuis le poste en catégories secondaires)",
                        item.idx,
                        item.title,
                        folders.len(),
                        names.join(", ")
                    ));
                }
            }
            let primary = self.primary_folder(item.idx);
            if let Some(&of_folder) = primary.and_then(|p| self.kind_by_folder.get(&p))
                && matches!(kind, ItemKind::Jingle | ItemKind::Other)
                && matches!(of_folder, ItemKind::Sweeper | ItemKind::Id)
            {
                kind = of_folder;
            }
            let hash = hash_path(&path);
            match seen.entry(hash.clone()) {
                Entry::Occupied(first) => {
                    // Deux items mAirList sur le meme fichier : le premier fait foi, le second lui est rattache (as-run, campagnes, horloges).
                    let first = *first.get();
                    self.r.warn(format!(
                        "item #{} « {} » : même fichier que l'item #{first} ({path}) : fusionné avec lui",
                        item.idx, item.title
                    ));
                    self.r.add("elements en doublon de fichier", 1);
                    duplicates.push((item.idx, first));
                    continue;
                }
                Entry::Vacant(place) => place.insert(item.idx),
            };
            let known = existing.get(&hash).copied();
            self.r
                .add(if known.is_some() { "elements mis a jour" } else { "elements crees" }, 1);
            batch.push(Incoming {
                item,
                kind,
                path,
                hash,
                known,
                category_id: primary.and_then(|p| self.category_by_folder.get(&p)).copied().filter(|id| *id > 0),
                note,
                details: details.remove(&item.idx).unwrap_or_default(),
            });
            if batch.len() >= ITEM_BATCH {
                self.flush_items(std::mem::take(&mut batch)).await?;
            }
        }
        self.flush_items(batch).await?;
        for (duplicate, first) in duplicates {
            if let Some(&id) = self.media_by_item.get(&first) {
                self.media_by_item.insert(duplicate, id);
            }
        }
        if multi > 0 {
            self.r.add("elements multi-dossiers", multi);
        }
        if self.o.dry_run {
            return Ok(());
        }
        // Categories secondaires : une re-importation qui fait d'une categorie secondaire la principale retire la ligne (jamais les deux).
        let main_too = "EXISTS (SELECT 1 FROM `MediaItems` AS `m` WHERE `m`.`Id` = `MediaItemCategories`.`MediaItemId` \
                        AND `m`.`StationId` = ? AND `m`.`CategoryId` = `MediaItemCategories`.`CategoryId`)";
        db.query::<MediaItemCategory>()
            .filter(main_too, params![self.station_id()])
            .delete()
            .await?;
        // La nature d'une fiche a pu changer avec mAirList : ses categories secondaires d'une autre nature partent (meme regle que les gestes du poste).
        let with_secondary: Vec<i64> = db
            .rows(
                "SELECT DISTINCT `s`.`MediaItemId` FROM `MediaItemCategories` AS `s` JOIN `MediaItems` AS `m` ON `m`.`Id` = `s`.`MediaItemId` \
                 WHERE `m`.`StationId` = ?",
                &params![self.station_id()],
            )
            .await?;
        let dropped = drop_incompatible_secondary(&mut db, &with_secondary).await?;
        if dropped > 0 {
            self.r.add("categories secondaires retirees (nature)", dropped);
            self.r.warn(format!(
                "{dropped} catégorie(s) secondaire(s) retirée(s) : la nature de la fiche venue de mAirList ne va plus avec elles"
            ));
        }
        Ok(())
    }

    async fn flush_items(&mut self, batch: Vec<Incoming<'a>>) -> Result<()> {
        let mut db = self.db.context();
        let known: Vec<i64> = batch.iter().filter_map(|i| i.known).collect();
        let mut rows: HashMap<i64, Tracked<MediaItem>> = HashMap::new();
        if !known.is_empty() {
            let of_batch = db.query::<MediaItem>().filter("`Id` IN ?", params![list(known)]);
            rows.extend(of_batch.tracked_list().await?.into_iter().map(|row| (row.id, row)));
        }
        let (mut updated, mut updated_from) = (Vec::new(), Vec::new());
        let (mut created, mut created_from) = (Vec::new(), Vec::new());
        for incoming in batch {
            let known = incoming.known.and_then(|id| rows.remove(&id));
            let on_disk = if self.o.check_files && !is_virtual(incoming.kind) {
                Some(file_on_disk(incoming.path.clone()).await)
            } else {
                None
            };
            if on_disk == Some(None) {
                self.r.add("fichiers absents", 1);
            }
            let idx = incoming.item.idx;
            let mut fill = |row: &mut MediaItem| {
                incoming.fill(row, &mut self.r);
                if let Some(on_disk) = on_disk {
                    row.is_missing = on_disk.is_none();
                    if let Some((size, modified)) = on_disk {
                        row.file_size = size;
                        row.file_modified_at = modified;
                    }
                }
            };
            if let Some(mut row) = known {
                fill(&mut row);
                updated.push(row);
                updated_from.push(idx);
            } else {
                let mut row = MediaItem {
                    station_id: self.o.station_id,
                    file_path: incoming.path.clone(),
                    file_path_hash: incoming.hash.clone(),
                    added_at: incoming.item.created.unwrap_or_else(DateTime::utc_now),
                    ..Default::default()
                };
                fill(&mut row);
                created.push(row);
                created_from.push(idx);
            }
        }
        if self.o.dry_run {
            return Ok(());
        }
        let mut save = db.save();
        save.update_range(&mut updated).add_range(&mut created);
        save.commit().await?;
        self.media_by_item
            .extend(updated_from.into_iter().zip(updated.iter().map(|r| r.id)));
        self.media_by_item
            .extend(created_from.into_iter().zip(created.iter().map(|r| r.id)));
        Ok(())
    }

    // ------------------------------------------------------------------ regles

    async fn import_rules(&mut self, scheduling: &SchedulingService) -> Result<()> {
        let config = |key: &str| self.s.config.iter().find(|c| c.name == key).map(|c| c.value.as_str());
        let minutes = |key: &str| Some((parse_number(config(key)?)? * 60.0).round_ties_even() as i32);
        let penalty = |key: &str| Some(parse_int(config(key)?)?.saturating_mul(10));
        let rules = scheduling.rules(self.station_id()).await?;
        let rules = RotationRulesDto {
            artist_separation_min: minutes("ArtistSeparation").unwrap_or(rules.artist_separation_min),
            title_separation_min: minutes("TitleSeparation").unwrap_or(rules.title_separation_min),
            track_separation_min: minutes("TrackSeparation").unwrap_or(rules.track_separation_min),
            // En C#, sans ce reglage dans mAirList, la valeur de la station etait multipliee par 10 a chaque import.
            max_penalty: penalty("MaxPenalty").unwrap_or(rules.max_penalty),
            artist_penalty: penalty("ArtistSeparationPenalty").unwrap_or(50),
            title_penalty: penalty("TitleSeparationPenalty").unwrap_or(80),
            track_penalty: penalty("TrackSeparationPenalty").unwrap_or(100),
            ..rules
        };
        scheduling.save_rules(self.station_id(), &rules).await?;
        self.r.add("regles de station", 1);

        // Surcharges par dossier (SchedulerSettingsOverride = on) appliquees a la categorie du dossier et a ses descendants sans surcharge propre.
        let mut by_folder: HashMap<i64, HashMap<String, &str>> = HashMap::new();
        for c in &self.s.folder_config {
            by_folder.entry(c.folder).or_default().entry(upper(&c.name)).or_insert(&c.value);
        }
        by_folder.retain(|_, config| config.get("SCHEDULERSETTINGSOVERRIDE").is_some_and(|on| eq_ignore_case(on, "on")));
        for f in &self.s.folders {
            let parent = |f: &&MlFolder| self.folders.get(&f.parent?).copied();
            let config = std::iter::successors(Some(f), parent).take(32).find_map(|f| by_folder.get(&f.idx));
            let (Some(config), Some(&category_id)) = (config, self.category_by_folder.get(&f.idx)) else {
                continue;
            };
            let minutes = |key: &str| Some((parse_number(config.get(key)?)? * 60.0).round_ties_even() as i32);
            let rule = CategoryRuleDto {
                category_id,
                title_separation_min: minutes("TITLESEPARATION"),
                artist_separation_min: minutes("ARTISTSEPARATION"),
                max_per_hour: None,
                track_separation_min: minutes("TRACKSEPARATION"),
                album_separation_min: None,
                max_penalty: config.get("MAXPENALTY").and_then(|v| parse_int(v)).map(|p| p.saturating_mul(10)),
            };
            scheduling.save_category_rule(&rule).await?;
            self.r.add("surcharges par categorie", 1);
        }
        Ok(())
    }

    // ------------------------------------------------------------------ listes d'ecran + evenements d'insertion

    async fn import_lists(&mut self, scheduling: &SchedulingService) -> Result<()> {
        let events = EventService::new(self.db);
        let station_id = self.station_id();
        let mut screens: Vec<_> = self.s.subplaylists.iter().collect();
        screens.sort_by_key(|s| s.idx);
        for (screen, order) in screens.into_iter().zip(1..) {
            // Code et minute : imposes par la correspondance (screens), sinon minute lue dans le nom (« Écran pub H15 » → ECRAN15, a H+15).
            let (code, minute, _) = self.mapping.screen_for(screen);
            let seconds = screen.target_duration_sec;
            let list = LogListDto {
                id: 0,
                station_id,
                code: code.clone(),
                name: screen.name.trim().to_owned(),
                insert_offset_min: minute,
                sort_order: order,
                target_ms: (seconds > 0).then(|| seconds.saturating_mul(1000)),
            };
            let list = scheduling.save_list(&list).await?;
            self.list_by_subplaylist.insert(screen.idx, list.id);
            self.r.add("listes d'ecran", 1);
            let Some(minute) = minute else { continue };
            // En suivant, sans heure fixe : l'ecran part a la fin du titre en cours, comme le conteneur mAirList place apres le bloc musical.
            let name = format!("Écran {code}");
            let insert = PlayoutAction::InsertList {
                list: code,
                position: InsertPosition::Next,
                timing: EntryTiming::Normal,
                offset_seconds: 0,
            };
            let event = EventDto {
                id: 0,
                station_id,
                actions_xml: ActionList::new(Some(&name), vec![insert]).to_xml()?,
                name,
                is_enabled: true,
                schedule: EventSchedule::hourly(&minute.to_string(), 0, 0).to_dto(),
                last_fired_utc: None,
                next_utc: None,
            };
            events.save_event(&event, Some("migration mAirList")).await?;
            self.r.add("evenements d'ecran", 1);
        }
        Ok(())
    }

    // ------------------------------------------------------------------ sequences musicales (musictemplates)

    async fn import_sequences(&mut self, scheduling: &SchedulingService) -> Result<()> {
        let existing = scheduling.templates(self.station_id()).await?;
        for template in &self.s.music_templates {
            let name = &template.name;
            let Some(slots) = self.convert_sequence(template) else { continue };
            if slots.is_empty() {
                self.r.warn(format!("séquence « {name} » : aucun créneau, ignorée"));
                continue;
            }
            let code = slug(name, CODE_LENGTH);
            let sequence = MusicTemplateDto {
                id: existing.iter().find(|t| eq_ignore_case(&t.code, &code)).map_or(0, |t| t.id),
                station_id: self.station_id(),
                code,
                name: name.trim().to_owned(),
                notes: Some("Import mAirList".to_owned()),
                slots,
                delete_blockers: None,
            };
            let saved = scheduling.save_template(&sequence).await?;
            self.sequence_by_template.insert(template.idx, saved.id);
            self.r.add("sequences musicales", 1);
        }
        Ok(())
    }

    /// `None` : XML illisible.
    fn convert_sequence(&mut self, template: &MlTemplate) -> Option<Vec<MusicTemplateSlotDto>> {
        let name = &template.name;
        let page = self.read_xml(&format!("séquence « {name} »"), &template.xml)?;
        let mut slots: Vec<MusicTemplateSlotDto> = Vec::new();
        for config in page.descendants().filter(|n| n.has_tag_name("BlockConfig")) {
            let block = config.attribute("Block").and_then(parse_int).unwrap_or(1);
            for item in config.children().filter(|n| n.has_tag_name("BlockConfigItem")) {
                let folder = item.attribute("Folder").unwrap_or_default();
                let known = parse_long(Some(folder)).and_then(|f| self.category_by_folder.get(&f).zip(self.folders.get(&f)));
                if let Some((&category_id, of_folder)) = known {
                    slots.push(MusicTemplateSlotDto {
                        id: 0,
                        position: slots.len() as i32,
                        label: Some(of_folder.name.trim().to_owned()),
                        source: category_source(category_id),
                        block,
                    });
                } else {
                    let mode = child(item, "Mode").map_or_else(|| "?".to_owned(), text_of);
                    self.r.warn(format!(
                        "séquence « {name} » bloc {block} : créneau « {folder} » ({mode}) non transposable, ignoré"
                    ));
                }
            }
        }
        Some(slots)
    }

    fn read_xml<'x>(&mut self, what: &str, xml: &'x str) -> Option<roxmltree::Document<'x>> {
        let options = roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        };
        match roxmltree::Document::parse_with_options(xml, options) {
            Ok(page) => Some(page),
            Err(error) => {
                self.r.warn(format!("{what} : XML illisible ({error})"));
                None
            }
        }
    }

    // ------------------------------------------------------------------ horloges (templates) et grille

    async fn import_clocks_and_grid(&mut self, scheduling: &SchedulingService) -> Result<()> {
        let station_id = self.station_id();
        let mut screen_of_template: HashMap<i64, i64> = HashMap::new();
        for a in &self.s.template_assignments {
            let screen = screen_of_template.entry(a.template).or_insert(a.subplaylist);
            *screen = a.subplaylist.min(*screen);
        }
        let existing = scheduling.clocks(station_id).await?;
        let lists = scheduling.lists(station_id).await?;
        for template in &self.s.templates {
            let list_id = screen_of_template
                .get(&template.idx)
                .and_then(|screen| self.list_by_subplaylist.get(screen))
                .copied()
                .unwrap_or(0);
            let target_ms = lists.iter().find(|l| l.id == list_id).and_then(|l| l.target_ms);
            let Some(slots) = self.convert_template(template, list_id, target_ms) else {
                continue;
            };
            let code = slug(&template.name, CODE_LENGTH);
            let clock = ClockDto {
                id: existing.iter().find(|c| eq_ignore_case(&c.code, &code)).map_or(0, |c| c.id),
                station_id,
                code,
                name: template.name.trim().to_owned(),
                color: Some(if list_id == 0 { "#4A90E2" } else { "#E74C3C" }.to_owned()),
                notes: Some("Import mAirList".to_owned()),
                slots,
                log_list_id: list_id,
            };
            match scheduling.save_clock(&clock, None).await {
                Ok(saved) => {
                    self.clock_by_template.insert(template.idx, saved.id);
                    self.r.add("horloges", 1);
                }
                Err(CoreError::Argument(why)) => self.r.warn(format!("horloge « {} » refusée : {why}", template.name)),
                Err(error) => return Err(error),
            }
        }

        // Grille : Default → cases ; Special → signale (une exception datee ne se deduit pas d'une regle recurrente).
        let mut sequence_by_cell = HashMap::new();
        for a in &self.s.music_template_assignments {
            if eq_ignore_case(&a.condition, "Default") {
                sequence_by_cell.entry((a.subplaylist, a.weekday, a.hour)).or_insert(a.template);
            }
        }
        let mut cells = Vec::new();
        for a in &self.s.template_assignments {
            let (weekday, hour, template) = (a.weekday, a.hour, a.template);
            if !eq_ignore_case(&a.condition, "Default") {
                self.r.warn(format!(
                    "affectation « {} » jour {weekday} {hour}h → modèle #{template} : non reprise (à poser en exception de date si besoin)",
                    a.condition
                ));
                continue;
            }
            let Some(&clock_id) = self.clock_by_template.get(&template) else {
                self.r
                    .warn(format!("case jour {weekday} {hour}h : modèle #{template} sans horloge convertie"));
                continue;
            };
            let list_id = if a.subplaylist == 0 {
                Some(0)
            } else {
                self.list_by_subplaylist.get(&a.subplaylist).copied()
            };
            let Some(log_list_id) = list_id else {
                self.r
                    .warn(format!("case jour {weekday} {hour}h : sous-playlist #{} inconnue", a.subplaylist));
                continue;
            };
            let sequence = sequence_by_cell.get(&(a.subplaylist, weekday, hour));
            cells.push(GridAssignmentDto {
                day_of_week: weekday % 7,
                hour,
                clock_id,
                log_list_id,
                music_template_id: sequence.and_then(|s| self.sequence_by_template.get(s)).copied(),
                ..Default::default()
            });
        }
        if !cells.is_empty() {
            scheduling.set_grid(station_id, &cells).await?;
            self.r.add("cases de grille", cells.len() as i32);
        }
        Ok(())
    }

    /// Un modele d'heure mAirList → creneaux d'horloge ; `None` s'il n'en donne aucun. Le temps `t_ms` suit la structure pour placer les reperes et les cibles de
    /// remplissage.
    fn convert_template(&mut self, t: &MlTemplate, list_id: i32, target_ms: Option<i32>) -> Option<Vec<ClockSlotDto>> {
        let what = format!("horloge « {} »", t.name);
        let page = self.read_xml(&what, &t.xml)?;
        let mut slots: Vec<ClockSlotDto> = Vec::new();
        let mut t_ms = 0i64;
        let hour_ms = i64::from(HOUR_MS);
        let screen_end = if list_id == 0 {
            hour_ms
        } else {
            target_ms.unwrap_or(90_000).into()
        };
        for e in page.root_element().children().filter(|n| n.has_tag_name("DBTemplateItem")) {
            let class = e.attribute("Class").unwrap_or_default();
            let duration = e.attribute("Duration").and_then(parse_number).unwrap_or(0.0);
            let duration_ms = (duration * 1000.0) as i64;
            let block = e.attribute("Block").and_then(parse_int).unwrap_or(1);
            let is_hard = eq_ignore_case(e.attribute("Timing").unwrap_or_default(), "Hard");
            let fix_time = || fix_time_ms(e.attribute("FixTime"));
            let title = || e.attribute("ItemTitle").map(str::to_owned);
            let slot = ClockSlotDto {
                position: slots.len() as i32,
                block: 1,
                ..Default::default()
            };
            let marker = |offset_ms: i64| ClockSlotDto {
                kind: ClockSlotKind::Marker,
                label: title(),
                timing: if is_hard { 1 } else { 2 },
                offset_ms: offset_ms.clamp(0, hour_ms) as i32,
                ..slot.clone()
            };
            match class {
                "StartOfHour" => slots.push(marker(0)),
                "EndOfHour" => slots.push(marker(fix_time().unwrap_or(hour_ms))),
                "Random" => {
                    let folder = parse_long(e.attribute("Folder")).unwrap_or(-1);
                    let known = self.category_by_folder.get(&folder).zip(self.folders.get(&folder));
                    let Some((&category_id, of_folder)) = known else {
                        self.r.warn(format!("{what} : dossier #{folder} inconnu, créneau ignoré"));
                        continue;
                    };
                    let fills = duration > 0.0;
                    if fills {
                        t_ms += duration_ms;
                    }
                    slots.push(ClockSlotDto {
                        kind: if fills { ClockSlotKind::Fill } else { ClockSlotKind::Pick },
                        label: Some(of_folder.name.trim().to_owned()),
                        source: category_source(category_id),
                        fill_until_ms: fills.then(|| t_ms.min(screen_end) as i32),
                        ..slot
                    });
                }
                "Specific" => {
                    let item = parse_long(e.attribute("Item")).unwrap_or(-1);
                    let Some(&media_id) = self.media_by_item.get(&item) else {
                        self.r.warn(format!("{what} : élément fixe #{item} non importé, créneau ignoré"));
                        continue;
                    };
                    // FixTime dans un ecran (« jingle de fermeture a 1:50 ») est cosmetique chez mAirList : chez nous un repere ferait attendre en silence. Garde
                    // seulement en liste principale.
                    let fix = fix_time().filter(|_| list_id == 0);
                    slots.push(ClockSlotDto {
                        kind: ClockSlotKind::Item,
                        label: self.items.get(&item).map(|i| i.title.clone()),
                        media_item_id: Some(media_id),
                        timing: if fix.is_none() { 0 } else { 2 },
                        offset_ms: fix.unwrap_or(0).clamp(0, hour_ms) as i32,
                        ..slot
                    });
                    if duration > 0.0 && fix.is_none() {
                        t_ms += duration_ms;
                    }
                }
                "MusicBlock" => {
                    t_ms += duration_ms;
                    slots.push(ClockSlotDto {
                        kind: ClockSlotKind::Fill,
                        label: Some(format!("Bloc {block}")),
                        fill_until_ms: Some(t_ms.min(hour_ms) as i32),
                        block,
                        ..slot
                    });
                }
                "MusicFill" => slots.push(ClockSlotDto {
                    kind: ClockSlotKind::Fill,
                    label: Some(format!("Bloc {block} (fin d'heure)")),
                    block,
                    ..slot
                }),
                "AllFromSubPlaylist" | "SubPlaylistContainer" => {
                    // Ecrans dans l'heure (complement ADR-0011 du 2026-09-30) : un creneau Ecran recopie ici les lignes de l'heure de l'ecran, comme le conteneur
                    // mAirList : enchaine, sans heure fixe ni repere (l'ecran suit le bloc musical ; un repere ferait attendre en silence si le bloc finit tot). Le
                    // compteur de temps garde la projection de l'ecran a sa minute (H+15, H+45) pour les bornes des blocs suivants. L'evenement InsertList de la
                    // liste reste : il n'insere pas un ecran deja integre.
                    let idx = parse_long(e.attribute("SubPlaylist")).unwrap_or(0);
                    let screen = self.s.subplaylists.iter().find(|s| s.idx == idx);
                    let minute = screen.and_then(|s| self.mapping.screen_for(s).1);
                    if let Some(&screen_list) = self.list_by_subplaylist.get(&idx).filter(|_| list_id == 0) {
                        slots.push(ClockSlotDto {
                            kind: ClockSlotKind::ListInsert,
                            label: screen.map(|s| s.name.trim().to_owned()),
                            log_list_id: Some(screen_list),
                            ..slot
                        });
                    } else {
                        let why = if list_id == 0 {
                            "sans liste importée"
                        } else {
                            "dans une horloge d'écran"
                        };
                        self.r
                            .warn(format!("{what} : écran (sous-playlist #{idx}) {why}, seul son temps est réservé"));
                    }
                    let projected = minute.map_or(t_ms, |minute| i64::from(minute) * 60_000);
                    t_ms = t_ms.max(projected) + duration_ms;
                }
                "Advertising" => slots.push(ClockSlotDto {
                    kind: ClockSlotKind::AdBreak,
                    label: Some("Écran".to_owned()),
                    ..slot
                }),
                "External" => {
                    let is_hook = |n: &Node<'_, '_>| n.has_tag_name("PlaylistItem") && n.attribute("Class") == Some("AutoHookContainer");
                    let Some(hook) = e.descendants().find(is_hook) else {
                        self.r.warn(format!("{what} : élément External non reconnu, ignoré"));
                        continue;
                    };
                    let count = child(hook, "Count").and_then(|c| parse_int(&text_of(c))).unwrap_or(1);
                    slots.push(ClockSlotDto {
                        kind: ClockSlotKind::AutoHook,
                        label: Some(child(hook, "Title").map_or_else(|| "Extraits à venir".to_owned(), text_of)),
                        max_items: Some(count.clamp(1, 10)),
                        ..slot
                    });
                }
                _ => self
                    .r
                    .warn(format!("{what} : classe « {class} » non prise en charge, créneau ignoré")),
            }
        }
        (!slots.is_empty()).then_some(slots)
    }

    // ------------------------------------------------------------------ campagnes

    async fn import_campaigns(&mut self, scheduling: &SchedulingService) -> Result<()> {
        let station_id = self.station_id();
        let existing = scheduling.campaigns(station_id, true).await?;
        let today = Local::now().date_naive();
        for c in &self.s.campaigns {
            let media = self.media_by_item.get(&c.item).zip(self.items.get(&c.item));
            let Some((&media_item_id, item)) = media else {
                self.r
                    .warn(format!("campagne #{} : spot #{} non importé, ignorée", c.campaign, c.item));
                continue;
            };
            let day = |at: Option<DateTime>| at.map(DateTime::date);
            let start: NaiveDate = day(c.not_before).unwrap_or(today);
            let end = day(c.not_after).or(day(c.not_before)).unwrap_or(today).max(start);
            let described = c.description.as_deref().map(str::trim).filter(|d| !d.is_empty());
            let name = described.map_or_else(|| format!("{} · {}", item.title, start.format("%d/%m/%Y")), str::to_owned);
            let mut slots = Vec::new();
            for e in self
                .s
                .campaign_entries
                .iter()
                .filter(|e| (e.item, e.campaign) == (c.item, c.campaign))
            {
                let Some(&log_list_id) = self.list_by_subplaylist.get(&e.block.into()) else {
                    self.r
                        .warn(format!("campagne « {name} » : écran (bloc) {} sans liste, passage ignoré", e.block));
                    continue;
                };
                slots.push(AdCampaignSlotDto {
                    day_of_week: e.weekday % 7,
                    hour: e.hour,
                    log_list_id,
                    count: 1,
                });
            }
            let campaign = AdCampaignDto {
                id: existing.iter().find(|k| eq_ignore_case(&k.name, &name)).map_or(0, |k| k.id),
                station_id,
                name,
                advertiser: Some(item.artist.clone()).filter(|a| !is_blank(Some(a))),
                media_item_id,
                start_date: start,
                end_date: end,
                priority: c.priority,
                is_active: c.enabled,
                notes: Some("Import mAirList".to_owned()),
                slots,
                media_title: None,
                media_duration_ms: None,
            };
            match scheduling.save_campaign(&campaign).await {
                Ok(_) => self.r.add("campagnes", 1),
                Err(CoreError::Argument(why)) => self.r.warn(format!("campagne « {} » refusée : {why}", campaign.name)),
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------ as-run (playlistlog)

    async fn import_as_run(&mut self, source: &dyn MairListSource) -> Result<()> {
        let mut db = self.db.context();
        let imported = db
            .query::<AsRunEntry>()
            .filter("`StationId` = ? AND `Source` = 'mairlist'", params![self.station_id()]);
        if imported.any().await? {
            self.r.warn(
                "as-run : des lignes « mairlist » existent déjà pour cette station ; l'historique n'est pas réimporté (supprimer les lignes Source = mairlist pour recommencer)",
            );
            return Ok(());
        }
        let mut counts: BTreeMap<i64, (i32, DateTime)> = BTreeMap::new();
        let mut batch = Vec::with_capacity(AS_RUN_BATCH);
        let (mut total, mut unknown) = (0, 0);
        let mut log = source.play_log(self.o.as_run_from_local);
        while let Some(line) = log.next().await {
            let entry = self.to_as_run(line?);
            if let Some(media_id) = entry.media_item_id {
                let (count, last) = counts.entry(media_id).or_insert((0, entry.started_at_utc));
                *count += 1;
                *last = entry.started_at_utc.max(*last);
            } else {
                unknown += 1;
            }
            batch.push(entry);
            total += 1;
            if batch.len() >= AS_RUN_BATCH {
                db.add_range(&mut batch).await?;
                batch.clear();
            }
        }
        db.add_range(&mut batch).await?;
        self.r.add("as-run importes", total);
        if unknown > 0 {
            self.r.add("as-run sans element", unknown);
        }

        // Compteurs de diffusion : memoire de separation du generateur des le premier jour.
        let ids: Vec<i64> = counts.keys().copied().collect();
        let mut updated = 0;
        for chunk in ids.chunks(ITEM_BATCH) {
            let of_chunk = db.query::<MediaItem>().filter("`Id` IN ?", params![list(chunk.iter().copied())]);
            let mut rows = of_chunk.tracked_list().await?;
            for row in &mut rows {
                if let Some(&(count, last)) = counts.get(&row.id) {
                    row.play_count = count;
                    row.last_played_at = Some(last);
                    updated += 1;
                }
            }
            let mut save = db.save();
            save.update_range(&mut rows);
            save.commit().await?;
        }
        self.r.add("compteurs de diffusion", updated);
        Ok(())
    }

    fn to_as_run(&self, l: MlPlayLog) -> AsRunEntry {
        let utc = local_to_utc(l.start_local, self.tz);
        let item = l.item.and_then(|i| self.items.get(&i));
        let duration = l.duration.or(item.and_then(|i| i.duration)).unwrap_or(0.0);
        let played_ms = to_ms(duration);
        let key = match l.unique_id.filter(|u| !u.is_empty()) {
            Some(id) => format!("ml:{id}"),
            None => {
                let item = l.item.map(|i| i.to_string()).unwrap_or_default();
                format!("ml:{}:{item}", l.start_local.ticks())
            }
        };
        let listeners = |n: Option<i64>| n.filter(|n| *n > 0).map(|n| n as i32);
        AsRunEntry {
            station_id: self.station_id(),
            media_item_id: l.item.and_then(|i| self.media_by_item.get(&i)).copied(),
            kind: item.map_or(ItemKind::Other, |i| kind_for_type(&i.kind)),
            title: item.map(|i| truncate(&i.title, 256).to_owned()).unwrap_or_default(),
            artist: item.map(|i| truncate(&i.artist, 256).to_owned()).unwrap_or_default(),
            started_at_utc: utc,
            ended_at_utc: (played_ms > 0).then(|| utc.add_ms(played_ms.into())),
            played_ms,
            source: "mairlist".to_owned(),
            holder_name: truncate(l.studio.as_deref().unwrap_or_default(), 128).to_owned(),
            client_key: truncate(&key, 160).to_owned(),
            received_at_utc: utc,
            listeners_start: listeners(l.listeners_start),
            listeners_end: listeners(l.listeners_stop),
            ..Default::default()
        }
    }
}

/// Heure d'hiver quand l'heure locale existe deux fois ; une heure de moins quand elle n'existe pas (passage a l'heure d'ete).
fn local_to_utc(local: DateTime, zone: TimeZone) -> DateTime {
    let local = local.naive();
    let utc = match zone.from_local_datetime(&local) {
        LocalResult::Single(at) => at.naive_utc(),
        LocalResult::Ambiguous(a, b) => a.naive_utc().max(b.naive_utc()),
        LocalResult::None => local - chrono::TimeDelta::hours(1),
    };
    DateTime::new(utc, DateTimeKind::Utc)
}

/// Heure d'un repere : « hh:mm:ss », et les autres formes que lit `TimeSpan.TryParse` (« 1:50 », « 1.02:03:04.5 », un nombre de jours).
fn fix_time_ms(text: Option<&str>) -> Option<i64> {
    const DAY_MS: i64 = 86_400_000;
    let number = |digits: &str| {
        let is_number = !digits.is_empty() && digits.len() <= 8 && digits.bytes().all(|b| b.is_ascii_digit());
        digits.parse::<i64>().ok().filter(|_| is_number)
    };
    let text = text?.trim();
    let (sign, text) = text.strip_prefix('-').map_or((1, text), |t| (-1, t));
    let mut parts: Vec<&str> = text.split(':').collect();
    let day = match (parts.len(), parts[0].split_once('.')) {
        (1, None) => return Some(sign * number(text)? * DAY_MS),
        (2 | 3, Some((day, hour))) => {
            parts[0] = hour;
            number(day)?
        }
        (4, None) => number(parts.remove(0))?,
        (2 | 3, None) => 0,
        _ => return None,
    };
    let (hour, minute) = (number(parts[0])?, number(parts[1])?);
    let (second, fraction) = parts.get(2).map_or(("0", "0"), |s| s.split_once('.').unwrap_or((s, "0")));
    let second = number(second)?;
    let ms = number(&format!("{fraction:0<3}").chars().take(3).collect::<String>())?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some(sign * (day * DAY_MS + (hour * 3600 + minute * 60 + second) * 1000 + ms))
}

/// Taille et date d'un fichier present.
async fn file_on_disk(path: String) -> Option<(i64, DateTime)> {
    let read = move || {
        let file = std::fs::metadata(&path).ok().filter(std::fs::Metadata::is_file)?;
        Some((file.len() as i64, modified_utc(Path::new(&path)).ok()?))
    };
    tokio::task::spawn_blocking(read).await.ok()?
}

/// Ce que mAirList range hors de la fiche.
#[derive(Default)]
struct Details<'a> {
    cues: Vec<&'a MlCue>,
    attributes: Vec<&'a MlAttribute>,
    restriction: Option<&'a MlRestriction>,
}

/// Un element a ecrire.
struct Incoming<'a> {
    item: &'a MlItem,
    kind: ItemKind,
    path: String,
    hash: String,
    /// La fiche deja en base.
    known: Option<i64>,
    category_id: Option<i32>,
    note: Option<String>,
    details: Details<'a>,
}

impl Incoming<'_> {
    fn fill(&self, row: &mut MediaItem, report: &mut MairListImportReport) {
        let item = self.item;
        row.kind = self.kind;
        row.title = truncate(item.title.trim(), 256).to_owned();
        row.artist = truncate(item.artist.trim(), 256).to_owned();
        row.category_id = self.category_id;
        let total_ms = to_ms(item.total_duration.or(item.duration).unwrap_or(0.0));
        if total_ms > 0 {
            row.duration_ms = total_ms;
        }
        row.is_enabled = !matches!(self.kind, ItemKind::Command | ItemKind::Stream) || self.note.is_none();
        let gain = item.amplification.filter(|g| g.abs() > 0.01 && g.abs() <= 24.0);
        row.gain_override_db = gain.map(|g| (g * 100.0).round_ties_even() / 100.0);
        row.updated_at = DateTime::utc_now();
        self.fill_attributes(row);
        row.search_text = normalize_search_text(&[
            Some(&row.artist),
            Some(&row.title),
            row.album.as_deref(),
            row.album_artist.as_deref(),
        ]);
        if !self.details.cues.is_empty() {
            self.fill_cues(row);
        }
        self.fill_restriction(row, report);
    }

    /// Attributs libres → champs de la fiche ; le reste dans le commentaire.
    fn fill_attributes(&self, row: &mut MediaItem) {
        let comment = self.item.comment.as_deref().map(str::trim).filter(|c| !c.is_empty());
        let mut extra: Vec<String> = comment.into_iter().chain(self.note.as_deref()).map(str::to_owned).collect();
        for attribute in &self.details.attributes {
            let (name, v) = (attribute.name.trim(), attribute.value.trim());
            if v.is_empty() {
                continue;
            }
            let short = |max: usize| Some(truncate(v, max).to_owned());
            match upper(name).as_str() {
                "ANNÉE" | "ANNEE" | "DATE" => {
                    let year = parse_int(truncate(v, 4)).filter(|y| (1900..=2100).contains(y));
                    row.year = row.year.or(year);
                }
                "GENRE" => row.genre = short(64),
                "BPM" => {
                    if let Some(bpm) = parse_number(&v.replace(',', ".")).filter(|b| (20.0..=400.0).contains(b)) {
                        row.bpm = Some(bpm.round_ties_even() as i32);
                    }
                }
                "MOOD" => row.mood = short(32),
                "LANGUE" => row.language = short(8),
                "ISRC" => row.isrc = Some(truncate(&upper(&v.replace('-', "")), 16).to_owned()),
                "ALBUM" => row.album = short(256),
                "ALBUM ARTIST" | "ALBUMARTIST" => row.album_artist = short(256),
                "EDITEUR" | "ÉDITEUR" => row.publisher = short(128),
                "COPYRIGHT" | "LABEL" => row.label = short(128),
                "COMPOSITEUR" => row.composer = short(256),
                "LYRICIST" => row.author = short(256),
                "INITIALKEY" => row.musical_key = short(8),
                "PISTE" | "ENCODER" | "LYRICS" | "TRACKTOTAL" | "WWW" | "COMMENT" => {} // sans valeur pour l'antenne
                _ => extra.push(format!("{name} : {v}")),
            }
        }
        row.comment = (!extra.is_empty()).then(|| truncate(&extra.join(" · "), 1024).to_owned());
    }

    /// Marqueurs (secondes → ms). Les paires incoherentes sont abandonnees, pas corrigees.
    fn fill_cues(&self, row: &mut MediaItem) {
        let ms = |kind: &str| {
            self.details
                .cues
                .iter()
                .find(|c| eq_ignore_case(&c.kind, kind))
                .map(|c| to_ms(c.value))
        };
        let cue_in = ms("CueIn").unwrap_or(0);
        row.cue_in_ms = Some(cue_in).filter(|c| *c > 0);
        row.cue_out_ms = ms("CueOut").filter(|c| *c > cue_in);
        let end = row.cue_out_ms.unwrap_or(row.duration_ms);
        let inside = |kind: &str| ms(kind).filter(|x| *x > cue_in && *x <= end);
        row.segue_ms = inside("StartNext");
        row.intro_end_ms = inside("Ramp1");
        row.intro2_ms = inside("Ramp2");
        row.intro3_ms = inside("Ramp3");
        row.outro_start_ms = inside("Outro");
        if let (Some(from), Some(to)) = (inside("HookIn"), inside("HookOut"))
            && to > from
        {
            row.hook_in_ms = Some(from);
            row.hook_out_ms = Some(to);
            row.hook_fade_ms = inside("HookFade").filter(|f| *f > from && *f < to);
        }
        if let Some(from) = ms("FadeOut").filter(|f| *f > cue_in && *f < end) {
            row.fade_out_ms = Some(end - from);
        }
        if let Some(to) = ms("FadeIn").filter(|f| *f > cue_in) {
            row.fade_in_ms = Some((to - cue_in).min(30_000));
        }
        if let (Some(from), Some(to)) = (inside("LoopIn"), inside("LoopOut"))
            && to > from + 100
        {
            row.loop_in_ms = Some(from);
            row.loop_out_ms = Some(to);
        }
    }

    /// Masque 168 h : mAirList commence au lundi 0 h, le notre au dimanche (System.DayOfWeek).
    fn fill_restriction(&self, row: &mut MediaItem, report: &mut MairListImportReport) {
        row.week_mask = None;
        row.daypart_hours_mask = 0;
        row.daypart_days_mask = 0;
        let Some(restriction) = self.details.restriction else { return };
        let hours = &restriction.hours;
        if hours.len() == 168 && hours.bytes().all(|b| matches!(b, b'0' | b'1')) {
            let (monday_to_saturday, sunday) = hours.split_at(6 * 24);
            let ours = format!("{sunday}{monday_to_saturday}");
            row.week_mask = week_masks::normalize(Some(&ours)).map(str::to_owned);
            if row.week_mask.is_some() {
                report.add("masques 168 h", 1);
            }
        }
        let utc = |at: Option<DateTime>| at.map(|at| at.with_kind(DateTimeKind::Utc));
        row.start_date = utc(restriction.not_before);
        row.end_date = utc(restriction.not_after);
    }
}
