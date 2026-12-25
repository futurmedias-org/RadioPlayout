//! Porte de `MediaDeletionService.cs`.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use radio_automation::cartwall::CartwallLayout;
use radio_contracts::{
    DateTime, ItemKind, MediaDeleteRefusalDto, MediaDeleteRequest, MediaDeleteResultDto, MediaDeletedDto, MediaFileOutcome,
    media_delete_rules, sync_domains, text,
};
use radio_server_data::{
    ActionListRow, AdCampaign, AsRunEntry, AuditRow, CartwallLayoutRow, DbError, EventRow, MediaItem, MediaItemCategory, PlaylistEntryRow,
    RadioDb, RadioDbContext, ScanRoot, SyncBatch, TriggerBindingRow, VirtualFolderItem, list, params, sync_versions, transaction,
};
use radio_server_encoders::{BoxFuture, UtcNow};
use uuid::Uuid;

use crate::error::{CoreError, Result};
use crate::grid_time::floor_hour;
use crate::media_library_service::MOVE_CHUNK as CHUNK;
use crate::support::{count32, distinct, file_message, full_path};

/// Etats d'une ligne de la playlist d'antenne encore a jouer (`EntryStatus`) ; au-dela, elle est finie.
const QUEUED: i32 = 0;
const LOADED: i32 = 1;
const PLAYING: i32 = 2;
/// Voix posee sur une ligne : passe apres tous les etats de la ligne elle-meme.
const OVERLAY: i32 = -1;

/// Chemins qui ne sont pas des fichiers (`PlaylistEntry.CommandScheme`, `HookScheme`).
const COMMAND_SCHEME: &str = "command:";
const HOOK_SCHEME: &str = "hook:";

/// Une ligne de la playlist d'antenne tenue en memoire.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LivePlaylistEntry {
    pub media_item_id: Option<i64>,
    /// Element de la voix posee pendant la ligne.
    pub overlay_media_item_id: Option<i64>,
    /// `EntryStatus` : 0 en attente, 1 chargee, 2 a l'antenne ; le reste est fini.
    pub status: i32,
}

/// Playlist d'antenne de la station si ce processus la tient ; `None` sinon (seules les lignes en base font foi).
pub type LivePlaylist = Arc<dyn Fn() -> Option<Vec<LivePlaylistEntry>> + Send + Sync>;

/// Ce que la suppression d'elements a fait dans les heures a venir : lignes remplacees, lignes retirees (ou videes), et ce qui n'a pas pu se faire.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeletedItemsReport {
    pub replaced: i32,
    pub removed: i32,
    pub problems: Vec<String>,
}

/// Des elements viennent d'etre supprimes de la mediatheque.
#[derive(Debug, Clone)]
pub struct DeletedItems {
    pub station_id: i32,
    /// Element supprime et sa categorie.
    pub items: HashMap<i64, Option<i32>>,
    pub now_utc: DateTime,
    pub edited_by: Option<String>,
    pub edited_from: Option<String>,
}

/// Remplace ou retire, dans les heures planifiees a venir, les lignes d'elements supprimes : `SchedulingService.ReplaceDeletedItemsAsync`, qui vit avec la
/// programmation.
pub trait DeletedItemsScheduler: Send + Sync {
    fn replace_deleted_items(&self, deleted: DeletedItems) -> BoxFuture<'_, Result<DeletedItemsReport>>;
}

/// Suppression definitive dans la mediatheque (contrat 1.24, complement ADR-0035 du 2026-11-07) : plus de corbeille, la fiche et son fichier partent en un seul
/// geste, partage par l'API et la ligne de commande.
///
/// - Refus nommes, rien n'est ecrit pour l'element : a l'antenne, charge dans un deck ou a venir dans la playlist d'antenne (playlist en memoire de ce
///   processus et lignes en base), element fixe d'une horloge, spot d'une campagne (la cascade de la base supprimerait la campagne et sa preuve de passage),
///   sur le cartwall, insere par un evenement, un declencheur ou une liste d'actions, fichier que le serveur ne peut pas effacer.
/// - Fichier : efface, sauf s'il sert a une autre fiche (une autre station), s'il est hors des dossiers de la mediatheque (racines de scan, voice tracks : le
///   serveur n'efface jamais ailleurs, et aucun scan ne le reprendra) ou s'il est deja absent ; flux, commandes et extraits a venir n'en ont pas. Il est
///   d'abord renomme a l'ecart : si l'ecriture en base echoue, il reprend sa place ; efface seulement apres.
/// - Base, en une transaction : droits et duree recopies sur l'as-run (les releves les gardent), copies d'un doublon promues, appartenance aux dossiers
///   virtuels, fiche, une ligne d'audit par element (artiste, titre, chemin, sort du fichier).
/// - Ensuite, les heures planifiees a venir : [`DeletedItemsScheduler`]. L'as-run et les heures passees ou chargees ne changent jamais.
///
/// Sans `confirmed`, rien n'est ecrit : la reponse est l'apercu (question, refus, lignes des heures a venir touchees).
#[derive(Clone)]
pub struct MediaDeletionService {
    db: RadioDb,
    scheduler: Arc<dyn DeletedItemsScheduler>,
    extra_roots: Vec<PathBuf>,
    live_playlist: Option<LivePlaylist>,
    now: UtcNow,
}

/// Qui supprime.
#[derive(Debug, Clone, Default)]
pub struct DeletionAuthor {
    /// Compte (audit).
    pub user: String,
    /// Son adresse.
    pub remote: Option<String>,
    /// Son poste, note sur les heures modifiees.
    pub from: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilePlan {
    Delete,
    Missing,
    Shared,
    Outside,
    None,
}

impl FilePlan {
    fn text(self) -> &'static str {
        match self {
            FilePlan::Delete => "fichier supprimé",
            FilePlan::Missing => "fichier déjà absent",
            FilePlan::Shared => "fichier gardé (il sert à une autre fiche)",
            FilePlan::Outside => "fichier gardé (hors des dossiers de la médiathèque)",
            FilePlan::None => "sans fichier",
        }
    }

    fn outcome(self) -> MediaFileOutcome {
        match self {
            FilePlan::Delete => MediaFileOutcome::Deleted,
            FilePlan::Missing => MediaFileOutcome::AlreadyMissing,
            FilePlan::Shared => MediaFileOutcome::KeptShared,
            FilePlan::Outside => MediaFileOutcome::KeptOutside,
            FilePlan::None => MediaFileOutcome::NoFile,
        }
    }
}

/// Element a supprimer et ce qu'on a decide de son fichier.
struct Target {
    /// Sans la forme d'onde.
    item: MediaItem,
    name: String,
    plan: FilePlan,
    /// L'autre station qui se sert du fichier.
    shared_with: Option<String>,
    /// Fichier mis a l'ecart.
    aside: Option<PathBuf>,
}

/// Une copie devenue l'original : son numero, et le nom de l'element supprime.
type Promoted = (i64, String);

impl MediaDeletionService {
    /// `extra_roots` : dossiers ou le serveur range des fichiers en plus des racines de scan (voice tracks).
    pub fn new(
        db: &RadioDb,
        scheduler: Arc<dyn DeletedItemsScheduler>,
        extra_roots: impl IntoIterator<Item = PathBuf>,
        live_playlist: Option<LivePlaylist>,
    ) -> Self {
        MediaDeletionService {
            db: db.clone(),
            scheduler,
            extra_roots: extra_roots.into_iter().filter(|r| !text::is_blank(r.to_str())).collect(),
            live_playlist,
            now: Arc::new(DateTime::utc_now),
        }
    }

    pub fn with_clock(mut self, now: UtcNow) -> Self {
        self.now = now;
        self
    }

    /// Une fois confirmee, la suppression va au bout meme si l'appelant l'abandonne : ses fichiers sont a l'ecart pendant l'ecriture en base.
    pub async fn delete(&self, station_id: i32, request: &MediaDeleteRequest, author: &DeletionAuthor) -> Result<MediaDeleteResultDto> {
        let ids = distinct(&request.ids);
        if ids.is_empty() {
            return Err(CoreError::argument("Aucun élément à supprimer."));
        }
        if ids.len() > media_delete_rules::MAX_ITEMS as usize {
            return Err(CoreError::Argument(format!(
                "{} éléments au plus par suppression.",
                media_delete_rules::MAX_ITEMS
            )));
        }
        let mut db = self.db.context();
        let mut items = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(CHUNK) {
            let rows = db
                .query::<MediaItem>()
                .filter("`StationId` = ? AND `Id` IN ?", params![station_id, list(chunk)])
                .to_list_without(&["WaveformPeaks"])
                .await?;
            items.extend(rows);
        }
        let position: HashMap<i64, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        items.sort_by_key(|m| position[&m.id]);
        let ignored = (ids.len() - items.len()) as i32;

        let mut refused = self.refusals(&mut db, station_id, &items).await?;
        let mut refusals = Vec::new();
        let mut targets = Vec::new();
        for item in items {
            let name = media_delete_rules::label(Some(&item.artist), Some(&item.title));
            match refused.remove(&item.id) {
                Some(reason) => refusals.push(MediaDeleteRefusalDto {
                    id: item.id,
                    label: name,
                    reason,
                }),
                None => targets.push(Target {
                    item,
                    name,
                    plan: FilePlan::None,
                    shared_with: None,
                    aside: None,
                }),
            }
        }
        self.plan_files(&mut db, &mut targets).await?;
        let future_lines = self.future_lines(&mut db, station_id, &targets).await?;
        drop(db);

        if !request.confirmed {
            let count = targets.len() as i32;
            let kept = targets
                .iter()
                .filter(|t| matches!(t.plan, FilePlan::Shared | FilePlan::Outside))
                .count();
            let single = match targets.as_slice() {
                [only] => Some(only.name.as_str()),
                _ => None,
            };
            return Ok(MediaDeleteResultDto {
                deletable: count,
                ignored,
                future_lines,
                confirm_question: (count > 0).then(|| media_delete_rules::question(count, single)),
                confirm_detail: (count > 0).then(|| media_delete_rules::detail(count, future_lines, &refusals, kept as i32)),
                refused: refusals,
                ..Default::default()
            });
        }
        let (service, author) = (self.clone(), author.clone());
        let work = async move {
            let mut result = service.delete_confirmed(station_id, targets, refusals, &author).await?;
            result.ignored = ignored;
            result.future_lines = future_lines;
            Ok(result)
        };
        match tokio::spawn(SyncBatch::inherit(work)).await {
            Ok(result) => result,
            Err(error) => Err(CoreError::Io(io::Error::other(error))),
        }
    }

    async fn delete_confirmed(
        &self,
        station_id: i32,
        targets: Vec<Target>,
        mut refusals: Vec<MediaDeleteRefusalDto>,
        author: &DeletionAuthor,
    ) -> Result<MediaDeleteResultDto> {
        // 1) Fichiers mis a l'ecart : un refus ici (droits, verrou) laisse l'element intact.
        let mut deletable = Vec::with_capacity(targets.len());
        for mut target in targets {
            if target.plan == FilePlan::Delete {
                match set_aside(Path::new(&target.item.file_path)) {
                    Ok(aside) => target.aside = Some(aside),
                    Err(error) => {
                        refusals.push(refuse_file(&target, &error));
                        continue;
                    }
                }
            }
            deletable.push(target);
        }

        // 2) Base, en une seule transaction ; en cas d'echec, les fichiers reprennent leur place.
        let now = (self.now)();
        let applied = SyncBatch::run(&self.db, async {
            apply(&mut self.db.context(), station_id, &deletable, &refusals, author, now).await
        });
        let promoted = match applied.await {
            Ok(promoted) => promoted,
            Err(error) => {
                for target in &deletable {
                    put_back(target);
                }
                return Err(error);
            }
        };

        // 3) Fichiers effaces pour de bon.
        let mut notes = Vec::new();
        let mut deleted = Vec::with_capacity(deletable.len());
        let mut kept = Vec::new();
        for target in &deletable {
            let (id, name) = (target.item.id, &target.name);
            let mut outcome = target.plan.outcome();
            if let Some(aside) = &target.aside
                && let Err(error) = remove_if_present(aside)
            {
                outcome = MediaFileOutcome::SetAside;
                notes.push(format!(
                    "le fichier de « {name} » n'a pas pu être effacé : renommé à l'écart, à effacer à la main sur le serveur"
                ));
                tracing::warn!(
                    "Fichier de #{id} mis à l'écart sous {}, effacement impossible : {}",
                    aside.display(),
                    file_message(aside, &error)
                );
            }
            match outcome {
                MediaFileOutcome::KeptShared => kept.push(format!(
                    "fichier de « {name} » gardé : il sert aussi à {}",
                    target.shared_with.as_deref().unwrap_or("une autre station")
                )),
                MediaFileOutcome::KeptOutside => {
                    kept.push(format!("fichier de « {name} » gardé : hors des dossiers de la médiathèque"));
                }
                _ => {}
            }
            tracing::info!(
                "Médiathèque {station_id} : #{id} {name} supprimé par {} ({}, fichier {})",
                author.user,
                target.item.file_path,
                outcome.name().unwrap_or_default()
            );
            deleted.push(MediaDeletedDto {
                id,
                label: name.clone(),
                file_path: target.item.file_path.clone(),
                file: outcome,
            });
        }
        notes.extend(kept);
        notes.extend(promoted.into_iter().map(|(id, original)| {
            format!("une copie du même enregistrement (#{id}) reste dans la médiathèque et prend le relais de « {original} »")
        }));

        // 4) Heures planifiees a venir : nouveau tirage ou ligne retiree. Les elements sont deja supprimes : un echec ici se dit, il n'annule rien.
        let mut report = DeletedItemsReport::default();
        if !deletable.is_empty() {
            let work = self.scheduler.replace_deleted_items(DeletedItems {
                station_id,
                items: deletable.iter().map(|t| (t.item.id, t.item.category_id)).collect(),
                now_utc: now,
                edited_by: Some(author.user.clone()),
                edited_from: author.from.clone(),
            });
            match work.await {
                Ok(done) => report = done,
                Err(error) => {
                    notes.push(format!("heures à venir non mises à jour, à regénérer : {error}"));
                    tracing::warn!("Suppression dans la médiathèque : heures à venir non mises à jour : {error}");
                }
            }
        }
        notes.extend(report.problems.iter().map(|p| format!("heure non mise à jour, à regénérer : {p}")));
        notes.truncate(20);
        Ok(MediaDeleteResultDto {
            applied: true,
            deletable: deleted.len() as i32,
            refused: refusals,
            deleted,
            lines_replaced: report.replaced,
            lines_removed: report.removed,
            notes: Some(notes),
            ..Default::default()
        })
    }

    // ------------------------------------------------------------------ refus

    /// Ce qui empeche de supprimer, element par element ; la premiere raison trouvee suffit (l'antenne d'abord).
    async fn refusals(
        &self,
        db: &mut RadioDbContext,
        station_id: i32,
        items: &[MediaItem],
    ) -> std::result::Result<HashMap<i64, String>, DbError> {
        let ids: Vec<i64> = items.iter().map(|m| m.id).collect();
        let mut refused = Refusals::new(&ids);
        if ids.is_empty() {
            return Ok(refused.reasons);
        }

        // Playlist d'antenne : en memoire si ce processus la tient (la base est ecrite en differe), et en base (une antenne tenue ailleurs).
        let mut lines: Vec<LivePlaylistEntry> = self.live_playlist.as_ref().and_then(|live| live()).unwrap_or_default();
        for chunk in ids.chunks(CHUNK) {
            let rows = db
                .query::<PlaylistEntryRow>()
                .filter(
                    "`StationId` = ? AND `Status` < 3 AND (`MediaItemId` IN ? OR `OverlayMediaItemId` IN ?)",
                    params![station_id, list(chunk), list(chunk)],
                )
                .columns::<(Option<i64>, Option<i64>, i32)>("`MediaItemId`, `OverlayMediaItemId`, `Status`")
                .await?;
            lines.extend(
                rows.into_iter()
                    .map(|(media_item_id, overlay_media_item_id, status)| LivePlaylistEntry {
                        media_item_id,
                        overlay_media_item_id,
                        status,
                    }),
            );
        }
        let mut states: HashMap<i64, i32> = HashMap::new();
        for line in lines.iter().filter(|l| (QUEUED..=PLAYING).contains(&l.status)) {
            for (id, rank) in [(line.media_item_id, line.status), (line.overlay_media_item_id, OVERLAY)] {
                if let Some(id) = id {
                    let state = states.entry(id).or_insert(rank);
                    *state = (*state).max(rank);
                }
            }
        }
        for (id, rank) in states {
            refused.add(
                id,
                match rank {
                    PLAYING => "est à l'antenne : attendez la fin de sa diffusion",
                    LOADED => "est chargé dans un deck : retirez-le de la playlist d'abord",
                    QUEUED => "est à venir dans la playlist d'antenne : retirez-le de la playlist d'abord",
                    _ => "est une voix posée dans la playlist d'antenne : retirez la voix d'abord",
                },
            );
        }

        for chunk in ids.chunks(CHUNK) {
            // Element fixe d'une horloge : chaque heure generee le reprendrait.
            let mut slots = db
                .rows::<(i64, String)>(
                    "SELECT `s`.`MediaItemId`, `c`.`Code` FROM `ClockSlots` AS `s` JOIN `Clocks` AS `c` ON `c`.`Id` = `s`.`ClockId` \
                     WHERE `c`.`StationId` = ? AND `s`.`MediaItemId` IN ?",
                    &params![station_id, list(chunk)],
                )
                .await?;
            // Element fixe d'un cas d'un creneau Condition (contrat 1.30) : pareil, aux heures ou ce cas vaut.
            slots.extend(
                db.rows::<(i64, String)>(
                    "SELECT `b`.`MediaItemId`, `c`.`Code` FROM `ClockSlotBranches` AS `b` JOIN `ClockSlots` AS `s` ON `s`.`Id` = `b`.`ClockSlotId` \
                     JOIN `Clocks` AS `c` ON `c`.`Id` = `s`.`ClockId` WHERE `c`.`StationId` = ? AND `b`.`MediaItemId` IN ?",
                    &params![station_id, list(chunk)],
                )
                .await?,
            );
            for (id, mut codes) in group(slots) {
                codes.sort_by(|a, b| text::cmp_ordinal(a, b));
                let place = if codes.len() == 1 { "de l'horloge" } else { "des horloges" };
                let codes = Vec::from_iter(codes).join(", ");
                refused.add(id, format!("est un élément fixe {place} {codes} : changez ce créneau d'abord"));
            }
            // Spot d'une campagne : la base supprimerait la campagne, ses reservations et sa preuve de passage avec lui.
            let campaigns = db
                .query::<AdCampaign>()
                .filter("`StationId` = ? AND `MediaItemId` IN ?", params![station_id, list(chunk)])
                .order_by("`Id`")
                .columns::<(i64, String)>("`MediaItemId`, `Name`")
                .await?;
            for (id, names) in group(campaigns) {
                let names: Vec<String> = names.iter().map(|n| format!("« {n} »")).collect();
                let which = if names.len() == 1 { "la campagne" } else { "des campagnes" };
                refused.add(
                    id,
                    format!(
                        "est le spot de {which} {} : changez son spot ou supprimez la campagne d'abord (sa preuve de passage en dépend)",
                        names.join(", ")
                    ),
                );
            }
        }

        // Cartwall de la station.
        let cartwall = db
            .query::<CartwallLayoutRow>()
            .filter("`StationId` = ?", params![station_id])
            .first()
            .await?;
        match cartwall.map(|row| CartwallLayout::from_json(&row.json)) {
            None => {}
            Some(Ok(layout)) => {
                for (page, cell) in layout.pages.iter().flat_map(|p| p.cells.iter().map(move |c| (p, c))) {
                    if let Some(id) = cell.media_item_id {
                        let touch = cell.index + 1;
                        refused.add(
                            id,
                            format!(
                                "est sur le cartwall (page « {} », touche {touch}) : videz ce cart d'abord",
                                page.name
                            ),
                        );
                    }
                }
            }
            Some(Err(error)) => tracing::warn!("Cartwall de la station {station_id} illisible : {error}"),
        }

        // Evenements, declencheurs et listes d'actions qui l'inserent par son numero.
        let mut actions = Vec::new();
        let events = db.query::<EventRow>().filter("`StationId` = ?", params![station_id]);
        for (name, xml) in events.columns::<(String, String)>("`Name`, `ActionsXml`").await? {
            actions.push((format!("l'événement « {name} »"), xml));
        }
        let triggers = db.query::<TriggerBindingRow>().filter("`StationId` = ?", params![station_id]);
        for (name, key, xml) in triggers.columns::<(String, String, String)>("`Name`, `Key`, `ActionsXml`").await? {
            let shown = if text::is_blank(Some(&name)) { key } else { name };
            actions.push((format!("le déclencheur « {shown} »"), xml));
        }
        let lists = db.query::<ActionListRow>().filter("`StationId` = ?", params![station_id]);
        for (name, xml) in lists.columns::<(String, String)>("`Name`, `Xml`").await? {
            actions.push((format!("la liste d'actions « {name} »"), xml));
        }
        for (owner, xml) in actions {
            for id in inserted_ids(&xml) {
                refused.add(id, format!("est inséré par {owner} : changez cette action d'abord"));
            }
        }
        Ok(refused.reasons)
    }

    // ------------------------------------------------------------------ fichiers et heures a venir

    async fn plan_files(&self, db: &mut RadioDbContext, targets: &mut [Target]) -> std::result::Result<(), DbError> {
        if targets.is_empty() {
            return Ok(());
        }
        let scanned = db.query::<ScanRoot>().columns::<String>("`Path`").await?;
        let roots: Vec<PathBuf> = scanned
            .iter()
            .filter(|p| !text::is_blank(Some(p)))
            .map(PathBuf::from)
            .chain(self.extra_roots.iter().cloned())
            .map(|root| full_path(&root))
            .collect();
        let ids: HashSet<i64> = targets.iter().map(|t| t.item.id).collect();
        let hashes: IndexSet<String> = targets
            .iter()
            .map(|t| t.item.file_path_hash.clone())
            .filter(|h| !h.is_empty())
            .collect();
        let mut shared: HashMap<String, String> = HashMap::new();
        for chunk in Vec::from_iter(hashes).chunks(CHUNK) {
            let others = db
                .rows::<(i64, String, String)>(
                    "SELECT `m`.`Id`, `m`.`FilePathHash`, `s`.`Code` FROM `MediaItems` AS `m` JOIN `Stations` AS `s` ON `s`.`Id` = `m`.`StationId` \
                     WHERE `m`.`FilePathHash` IN ? ORDER BY `m`.`Id`",
                    &params![list(chunk)],
                )
                .await?;
            for (_, hash, station) in others.into_iter().filter(|(id, ..)| !ids.contains(id)) {
                shared.entry(hash).or_insert_with(|| format!("la station {station}"));
            }
        }
        for target in targets {
            let path = Path::new(&target.item.file_path);
            target.shared_with = shared.get(&target.item.file_path_hash).cloned();
            target.plan = if !has_file(&target.item) {
                FilePlan::None
            } else if target.shared_with.is_some() {
                FilePlan::Shared
            } else if !path.is_file() {
                FilePlan::Missing
            } else if !roots.iter().any(|root| is_under(&full_path(path), root)) {
                FilePlan::Outside
            } else {
                FilePlan::Delete
            };
        }
        Ok(())
    }

    /// Lignes des heures planifiees a venir, non chargees, qui programment ces elements (lignes et voix posees ; les copies d'un ecran integre suivent leur
    /// ecran).
    async fn future_lines(&self, db: &mut RadioDbContext, station_id: i32, targets: &[Target]) -> std::result::Result<i32, DbError> {
        let floor = floor_hour((self.now)());
        let ids: Vec<i64> = targets.iter().map(|t| t.item.id).collect();
        let mut count = 0;
        for chunk in ids.chunks(CHUNK) {
            count += db
                .scalar::<i64>(
                    "SELECT COUNT(*) FROM `LogEntries` AS `e` JOIN `LogHours` AS `h` ON `h`.`Id` = `e`.`LogHourId` \
                     WHERE `e`.`StationId` = ? AND `e`.`ScreenListId` IS NULL AND (`e`.`MediaItemId` IN ? OR `e`.`OverlayMediaItemId` IN ?) \
                     AND `h`.`State` <> 1 AND `h`.`HourStartUtc` >= ?",
                    &params![station_id, list(chunk), list(chunk), floor],
                )
                .await?
                .unwrap_or(0);
        }
        Ok(count32(count))
    }
}

/// Refus par element ; le premier motif reste.
struct Refusals {
    ids: HashSet<i64>,
    reasons: HashMap<i64, String>,
}

impl Refusals {
    fn new(ids: &[i64]) -> Self {
        Refusals {
            ids: ids.iter().copied().collect(),
            reasons: HashMap::new(),
        }
    }

    fn add(&mut self, id: i64, reason: impl Into<String>) {
        if self.ids.contains(&id) {
            self.reasons.entry(id).or_insert_with(|| reason.into());
        }
    }
}

/// Noms distincts par element, dans l'ordre d'apparition.
fn group(rows: Vec<(i64, String)>) -> IndexMap<i64, IndexSet<String>> {
    let mut groups: IndexMap<i64, IndexSet<String>> = IndexMap::new();
    for (id, name) in rows {
        groups.entry(id).or_default().insert(name);
    }
    groups
}

/// Numeros d'elements cites par une liste d'actions (attribut mediaItemId), sans dependre de la forme exacte de chaque action.
fn inserted_ids(xml: &str) -> Vec<i64> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let Ok(document) = roxmltree::Document::parse_with_options(xml, options) else {
        return Vec::new();
    };
    document
        .descendants()
        .filter_map(|e| e.attribute("mediaItemId")?.trim().parse().ok())
        .filter(|&id| id > 0)
        .collect()
}

/// Un fichier local : ni flux (adresse), ni commande, ni montage d'extraits rendu a la volee.
fn has_file(item: &MediaItem) -> bool {
    let path = item.file_path.as_str();
    !matches!(item.kind, ItemKind::Stream | ItemKind::Command | ItemKind::Hook)
        && !path.contains("://")
        && !path.starts_with(COMMAND_SCHEME)
        && !path.starts_with(HOOK_SCHEME)
        && Path::new(path).is_absolute()
}

fn is_under(path: &Path, root: &Path) -> bool {
    if cfg!(windows) {
        let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
        return lower(path).starts_with(lower(root)) && lower(path) != lower(root);
    }
    path.starts_with(root) && path != root
}

/// Renomme le fichier a l'ecart, dans son dossier : `.nom.numero.suppression`.
fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let aside = path.with_file_name(format!(".{name}.{}.suppression", Uuid::new_v4().simple()));
    std::fs::rename(path, &aside)?;
    Ok(aside)
}

fn refuse_file(target: &Target, error: &io::Error) -> MediaDeleteRefusalDto {
    let (id, name, path) = (target.item.id, &target.name, &target.item.file_path);
    tracing::warn!(
        "Suppression de #{id} {name} refusée : fichier {path} impossible à effacer ({})",
        file_message(Path::new(path), error)
    );
    let why = if error.kind() == io::ErrorKind::PermissionDenied {
        "le serveur n'a pas le droit d'effacer son fichier"
    } else {
        "le serveur ne peut pas effacer son fichier (dossier en lecture seule ou fichier ouvert)"
    };
    MediaDeleteRefusalDto {
        id,
        label: name.clone(),
        reason: format!("{why} : rien n'a été supprimé (voyez les droits du dossier sur le serveur)"),
    }
}

fn put_back(target: &Target) {
    let Some(aside) = &target.aside else { return };
    if let Err(error) = std::fs::rename(aside, &target.item.file_path) {
        tracing::error!(
            "Fichier {} non remis à sa place ({}) : {}",
            aside.display(),
            target.item.file_path,
            file_message(aside, &error)
        );
    }
}

/// `File.Delete` : un fichier deja parti n'est pas une erreur.
fn remove_if_present(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

async fn apply(
    db: &mut RadioDbContext,
    station_id: i32,
    deletable: &[Target],
    refusals: &[MediaDeleteRefusalDto],
    author: &DeletionAuthor,
    now: DateTime,
) -> Result<Vec<Promoted>> {
    transaction!(db, {
        let mut promoted = Vec::new();
        let by_id: HashMap<i64, &Target> = deletable.iter().map(|t| (t.item.id, t)).collect();
        let ids: Vec<i64> = deletable.iter().map(|t| t.item.id).collect();
        for chunk in ids.chunks(CHUNK) {
            // Jamais de campagne supprimee en silence par la cascade de la base, meme si elle est apparue depuis l'apercu.
            let campaigns = db.query::<AdCampaign>().filter("`MediaItemId` IN ?", params![list(chunk)]);
            if campaigns.any().await? {
                return Err(CoreError::invalid(
                    "Une campagne publicitaire vient d'être créée sur un de ces spots : rien n'a été supprimé, recommencez.",
                ));
            }
            keep_rights(db, station_id, chunk, &by_id).await?;

            // Copies d'un doublon : elles deviennent des originaux. Celles que la meme demande supprime n'ont pas a prendre le relais.
            let copies = db
                .query::<MediaItem>()
                .filter("`StationId` = ? AND `DuplicateOfId` IN ?", params![station_id, list(chunk)])
                .order_by("`Id`")
                .columns::<(i64, i64)>("`Id`, `DuplicateOfId`")
                .await?;
            let copies: Vec<(i64, i64)> = copies.into_iter().filter(|(id, _)| !by_id.contains_key(id)).collect();
            db.query::<MediaItem>()
                .filter("`Id` IN ?", params![list(copies.iter().map(|c| c.0))])
                .update("`DuplicateOfId` = NULL, `UpdatedAt` = ?", params![now])
                .await?;
            promoted.extend(copies.into_iter().map(|(id, original)| (id, by_id[&original].name.clone())));

            db.query::<VirtualFolderItem>()
                .filter("`MediaItemId` IN ?", params![list(chunk)])
                .delete()
                .await?;
            db.query::<MediaItemCategory>()
                .filter("`MediaItemId` IN ?", params![list(chunk)])
                .delete()
                .await?;
            db.query::<MediaItem>()
                .filter("`StationId` = ? AND `Id` IN ?", params![station_id, list(chunk)])
                .delete()
                .await?;
        }
        let line = |success: bool, details: String| AuditRow {
            at_utc: now,
            user: text::truncate(&author.user, 64).to_owned(),
            action: "media.delete".to_owned(),
            station_id: Some(station_id),
            remote_address: author.remote.clone(),
            success,
            details: Some(text::truncate(&details, 2048).to_owned()),
            ..Default::default()
        };
        let mut audit: Vec<AuditRow> = Vec::with_capacity(deletable.len() + refusals.len());
        audit.extend(deletable.iter().map(|t| {
            let details = format!("#{} {} · {} · {}", t.item.id, t.name, t.item.file_path, t.plan.text());
            line(true, details)
        }));
        audit.extend(
            refusals
                .iter()
                .map(|r| line(false, format!("#{} {} · refusé : {}", r.id, r.label, r.reason))),
        );
        db.add_range(&mut audit).await?;
        if !deletable.is_empty() {
            sync_versions::mark_changed(db, station_id, &[sync_domains::MEDIA]).await;
        }
        Ok::<_, CoreError>(promoted)
    })
}

/// Releves de droits : l'as-run garde ce que la fiche disait (le titre et l'artiste y sont deja).
async fn keep_rights(
    db: &mut RadioDbContext,
    station_id: i32,
    ids: &[i64],
    by_id: &HashMap<i64, &Target>,
) -> std::result::Result<(), DbError> {
    let aired = db
        .query::<AsRunEntry>()
        .filter("`StationId` = ? AND `MediaItemId` IN ?", params![station_id, list(ids)])
        .columns::<i64>("DISTINCT `MediaItemId`")
        .await?;
    for id in aired {
        let item = &by_id[&id].item;
        db.query::<AsRunEntry>()
            .filter("`StationId` = ? AND `MediaItemId` = ?", params![station_id, id])
            .update(
                "`Author` = ?, `Composer` = ?, `Publisher` = ?, `Label` = ?, `Isrc` = ?, `ItemDurationMs` = ?",
                params![
                    item.author.as_deref(),
                    item.composer.as_deref(),
                    item.publisher.as_deref(),
                    item.label.as_deref(),
                    item.isrc.as_deref(),
                    item.duration_ms
                ],
            )
            .await?;
    }
    Ok(())
}
