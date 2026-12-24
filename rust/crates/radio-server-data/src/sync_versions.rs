//! Versions de synchronisation des postes (contrat 1.14, ADR-0048).
//!
//! Tout contexte incremente les versions des domaines qu'il touche. Pendant l'enregistrement, ce qui change est releve (lignes, etat, colonnes) ;
//! apres, les stations sont resolues (identifiants definitifs) et l'increment part tout de suite, ou a la validation de la transaction ouverte, ou a
//! la fermeture du lot ([`SyncBatch`]). Les requetes d'ensemble (`update`, `delete`, SQL brut) ne sont pas vues : [`mark_changed`].

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use indexmap::IndexMap;
use radio_contracts::{DateTime, ItemKind, sync_domains, text};

use crate::db_errors::DbError;
use crate::encoder_entities::{EncoderProfileRow, NowPlayingSettingsRow};
use crate::entities::{Category, MediaItem, Station, VirtualFolder, VirtualFolderItem};
use crate::radio_db_context::{RadioDb, RadioDbContext};
use crate::scheduling_entities::*;
use crate::security_entities::ServerSettingRow;
use crate::sql::connection::Session;
use crate::sql::entity::Change;
use crate::sql::save::{Owner, SaveLog};
use crate::{Value, list, params};

entity! {
    /// Version de synchronisation d'un domaine pour une station (contrat 1.14, ADR-0048) : un compteur incremente a chaque enregistrement qui touche
    /// le domaine, quel que soit le processus. Jamais ecrite comme une entite : seulement par une requete d'increment atomique ([`mark_changed`] et les
    /// enregistrements), qui ne se releve pas elle-meme (pas de boucle).
    pub struct SyncVersionRow, table = "SyncVersions", key = (station_id, domain)
    {
        pub station_id: i32,
        pub domain: String,
        pub version: i64,
        pub updated_at_utc: DateTime,
    }
}

/// Creation de la table sur une base SQLite anterieure au contrat 1.14 (la creation du schema ne complete pas une base existante).
pub(crate) const SQLITE_CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS \"SyncVersions\" (\"StationId\" INTEGER NOT NULL, \"Domain\" TEXT NOT NULL, \"Version\" INTEGER NOT NULL, \"UpdatedAtUtc\" TEXT NOT NULL, \
    CONSTRAINT \"PK_SyncVersions\" PRIMARY KEY (\"StationId\", \"Domain\"))";

/// Un domaine a incrementer pour une station.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SyncChange {
    pub station_id: i32,
    pub domain: String,
}

impl SyncChange {
    pub fn new(station_id: i32, domain: impl Into<String>) -> Self {
        Self {
            station_id,
            domain: domain.into(),
        }
    }
}

type Changes = BTreeSet<SyncChange>;

// ------------------------------------------------------------------ signal

type Subscriber = Arc<dyn Fn(i32) + Send + Sync>;
static SUBSCRIBERS: Mutex<Vec<(u64, Subscriber)>> = Mutex::new(Vec::new());

/// Signal en memoire du processus : des versions viennent d'etre incrementees pour une station (apres validation de la transaction). Le WebSocket du
/// serveur d'antenne s'y abonne pour diffuser sans attendre sa lecture periodique de la table ; un autre processus (ligne de commande) n'a pas ce
/// signal, la lecture periodique le couvre.
pub struct SyncSignal {
    id: u64,
}

impl SyncSignal {
    /// S'abonne ; l'abonnement dure autant que la valeur rendue. L'appel vient de la tache qui a enregistre : il doit etre bref.
    #[must_use = "l'abonnement s'arrete quand cette valeur est liberee"]
    pub fn subscribe(callback: impl Fn(i32) + Send + Sync + 'static) -> SyncSignal {
        let mut subscribers = SUBSCRIBERS.lock().unwrap_or_else(PoisonError::into_inner);
        let id = subscribers.last().map_or(1, |(id, _)| id + 1);
        subscribers.push((id, Arc::new(callback)));
        SyncSignal { id }
    }

    pub(crate) fn raise(changes: &Changes) {
        let subscribers = SUBSCRIBERS.lock().unwrap_or_else(PoisonError::into_inner).clone();
        for station in changes.iter().map(|c| c.station_id).collect::<BTreeSet<_>>() {
            for (_, callback) in &subscribers {
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(station))).is_err() {
                    tracing::debug!("Synchronisation : abonne en echec");
                }
            }
        }
    }
}

impl Drop for SyncSignal {
    fn drop(&mut self) {
        SUBSCRIBERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(id, _)| *id != self.id);
    }
}

// ------------------------------------------------------------------ lecture et increment

/// Versions courantes d'une station, tous les domaines (0 = jamais modifie).
pub async fn read(ctx: &mut RadioDbContext, station_id: i32) -> Result<IndexMap<String, i64>, DbError> {
    let rows = ctx
        .query::<SyncVersionRow>()
        .filter("`StationId` = ?", params![station_id])
        .columns::<(String, i64)>("`Domain`, `Version`")
        .await?;
    let mut result: IndexMap<String, i64> = sync_domains::ALL.iter().map(|d| ((*d).to_owned(), 0)).collect();
    for (domain, version) in rows {
        if let Some(v) = result.get_mut(&domain) {
            *v = version;
        }
    }
    Ok(result)
}

/// Signale un changement que le contexte ne voit pas (requetes `update` et `delete`, SQL brut) : rattache a la transaction ou au lot en cours, sinon
/// incremente tout de suite.
pub async fn mark_changed(ctx: &mut RadioDbContext, station_id: i32, domains: &[&str]) {
    commit(ctx, domains.iter().map(|d| SyncChange::new(station_id, *d)).collect()).await;
}

/// Lot ouvert, transaction ouverte, ou increment immediat.
pub(crate) async fn commit(ctx: &mut RadioDbContext, mut changes: Changes) {
    changes.retain(|c| c.station_id > 0 && sync_domains::is_known(&c.domain));
    if changes.is_empty() || SyncBatch::current().is_some_and(|batch| batch.try_add(&changes)) {
        return;
    }
    if let Some(pending) = ctx.pending_changes() {
        pending.extend(changes);
        return;
    }
    bump_now(ctx.db(), &changes).await;
}

/// Incremente les domaines donnes (une requete) puis leve [`SyncSignal`]. Un echec est journalise et n'empeche jamais l'enregistrement metier (au pire
/// un poste recharge a la lecture suivante).
async fn bump_now(db: &RadioDb, changes: &Changes) {
    let bump = async {
        let mut session = db.pool().acquire().await?;
        upsert(&mut session, changes).await
    };
    match bump.await {
        Ok(()) => SyncSignal::raise(changes),
        Err(error) => tracing::warn!("Synchronisation : versions non incrementees ({}) : {error}", describe(changes)),
    }
}

/// Increment dans une transaction ouverte (juste avant sa validation). Un interblocage remonte : InnoDB a deja annule toute la transaction, la valider
/// ne garderait rien.
pub(crate) async fn bump_in_transaction(session: &mut Session, changes: &Changes) -> Result<(), DbError> {
    if changes.is_empty() {
        return Ok(());
    }
    match upsert(session, changes).await {
        Err(error) if error.is_deadlock() => Err(error),
        Err(error) => {
            tracing::warn!("Synchronisation : versions non incrementees ({}) : {error}", describe(changes));
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

fn describe(changes: &Changes) -> String {
    changes
        .iter()
        .map(|c| format!("{}@{}", c.domain, c.station_id))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Requete d'increment : une ligne par (station, domaine), creee a 1 ou incrementee. Triee par station puis domaine : pas d'interblocage entre deux
/// transactions.
async fn upsert(session: &mut Session, changes: &Changes) -> Result<(), DbError> {
    let now = DateTime::utc_now();
    let rows = vec!["(?, ?, 1, ?)"; changes.len()].join(", ");
    let params: Vec<Value> = changes.iter().flat_map(|c| params![c.station_id, &c.domain, now]).collect();
    let update = if session.is_mysql() {
        "ON DUPLICATE KEY UPDATE `Version` = `Version` + 1, `UpdatedAtUtc` = VALUES(`UpdatedAtUtc`)"
    } else {
        "ON CONFLICT(`StationId`, `Domain`) DO UPDATE SET `Version` = `Version` + 1, `UpdatedAtUtc` = excluded.`UpdatedAtUtc`"
    };
    let sql = format!("INSERT INTO `SyncVersions` (`StationId`, `Domain`, `Version`, `UpdatedAtUtc`) VALUES {rows} {update}");
    session.execute(&sql, &params).await.map(|_| ())
}

// ------------------------------------------------------------------ lots

/// Lot d'enregistrements (regeneration d'une periode, scan de la mediatheque, import) : tant qu'il est ouvert, les enregistrements de cette tache
/// s'y accumulent au lieu d'incrementer ; sa fermeture incremente une seule fois chaque domaine touche. Les lots s'emboitent (seul le plus exterieur
/// incremente).
///
/// En C#, le lot suit aussi les taches lancees pendant qu'il est ouvert ; ici, une tache lancee par `tokio::spawn` le reprend avec
/// [`SyncBatch::inherit`].
pub struct SyncBatch {
    db: RadioDb,
    outer: Option<Arc<SyncBatch>>,
    /// `None` : lot ferme.
    changes: Mutex<Option<Changes>>,
}

tokio::task_local! {
    static SCOPE: Arc<SyncBatch>;
}

/// Ferme le lot a la fin de son travail, y compris s'il est abandonne en route.
struct Closing(Arc<SyncBatch>);

impl Drop for Closing {
    fn drop(&mut self) {
        let Some(changes) = self.0.close() else { return };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let db = self.0.db.clone();
            runtime.spawn(async move { bump_now(&db, &changes).await });
        }
    }
}

impl SyncBatch {
    pub(crate) fn current() -> Option<Arc<SyncBatch>> {
        SCOPE.try_with(Arc::clone).ok()
    }

    /// Execute `work` dans un lot : `SyncBatch::run(&db, async { … }).await`.
    pub async fn run<F: Future>(db: &RadioDb, work: F) -> F::Output {
        let batch = Arc::new(SyncBatch {
            db: db.clone(),
            outer: Self::current(),
            changes: Mutex::new(Some(Changes::new())),
        });
        let closing = Closing(Arc::clone(&batch));
        let output = SCOPE.scope(Arc::clone(&batch), work).await;
        if let Some(changes) = batch.close() {
            bump_now(db, &changes).await;
        }
        drop(closing);
        output
    }

    /// Donne le lot en cours a une tache qui part sur un autre fil : `tokio::spawn(SyncBatch::inherit(async { … }))`.
    pub fn inherit<F: Future>(work: F) -> impl Future<Output = F::Output> {
        let current = Self::current();
        async move {
            match current {
                Some(batch) => SCOPE.scope(batch, work).await,
                None => work.await,
            }
        }
    }

    /// Faux si le lot est deja ferme (tache lancee pendant le lot et qui ecrit apres) : l'appelant incremente alors lui-meme.
    fn try_add(&self, changes: &Changes) -> bool {
        match self.changes.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            Some(pending) => {
                pending.extend(changes.iter().cloned());
                true
            }
            None => false,
        }
    }

    /// Ce qu'il reste a incrementer, une fois le lot exterieur servi.
    fn close(&self) -> Option<Changes> {
        let changes = self.changes.lock().unwrap_or_else(PoisonError::into_inner).take()?;
        let taken = changes.is_empty() || self.outer.as_ref().is_some_and(|outer| outer.try_add(&changes));
        (!taken).then_some(changes)
    }
}

// ------------------------------------------------------------------ ce que change un enregistrement

/// Champs d'exploitation d'un element de mediatheque : leur seule modification (passage a l'antenne, forme d'onde calculee) ne change pas ce que les
/// postes affichent.
const MEDIA_STATISTICS: &[&str] = &["LastPlayedAt", "PlayCount", "UpdatedAt", "WaveformPeaks", "WaveformMsPerColumn"];

/// Reglages serveur rattaches a une station (« prefixe:CODE ») qui sont des reglages de la station ; les verrous et mesures n'en sont pas.
const SETTING_PREFIXES: &[&str] = &["logger.", "filler.", "emergencyCategory", "scheduling.autoGenerate.", "stereotool."];
const SETTING_EXCLUSIONS: &[&str] = &["stereotool.latency"];

pub(crate) fn setting_station_code(key: &str) -> Option<&str> {
    let (prefix, code) = key.rsplit_once(':')?;
    let known = !prefix.is_empty()
        && !code.is_empty()
        && !SETTING_EXCLUSIONS.contains(&prefix)
        && SETTING_PREFIXES.iter().any(|p| prefix.starts_with(p));
    known.then_some(code)
}

/// Une entite dont tout changement touche un domaine.
macro_rules! notes {
    ($($name:ident: $entity:ident => $domain:ident, $owner:ident($field:ident);)*) => {$(
        pub(crate) fn $name(change: Change<'_, $entity>, log: &mut SaveLog) {
            log.notes.push((Owner::$owner(change.row().$field), sync_domains::$domain));
        }
    )*};
}

notes! {
    note_category: Category => CATEGORIES, Station(station_id);
    note_virtual_folder: VirtualFolder => MEDIA, Station(station_id);
    note_virtual_folder_item: VirtualFolderItem => MEDIA, Folder(virtual_folder_id);
    note_music_template: MusicTemplate => SEQUENCES, Station(station_id);
    note_music_template_slot: MusicTemplateSlot => SEQUENCES, Template(music_template_id);
    note_clock: Clock => CLOCKS, Station(station_id);
    note_clock_slot: ClockSlot => CLOCKS, Clock(clock_id);
    note_grid_assignment: GridAssignment => GRID, Station(station_id);
    note_grid_exception: GridException => GRID, Station(station_id);
    note_log_list: LogList => LISTS, Station(station_id);
    note_ad_campaign: AdCampaign => CAMPAIGNS, Station(station_id);
    note_ad_campaign_slot: AdCampaignSlot => CAMPAIGNS, Campaign(ad_campaign_id);
    note_rotation_rules: RotationRules => RULES, Station(station_id);
    note_category_rule: CategoryRule => RULES, Category(category_id);
    note_now_playing_settings: NowPlayingSettingsRow => SETTINGS, Station(station_id);
    note_encoder_profile: EncoderProfileRow => SETTINGS, Station(station_id);
}

pub(crate) fn note_station(change: Change<'_, Station>, log: &mut SaveLog) {
    if let Change::Modified { after, .. } = change {
        log.notes.push((Owner::Station(after.id), sync_domains::SETTINGS));
    }
}

pub(crate) fn note_media_item(change: Change<'_, MediaItem>, log: &mut SaveLog) {
    if !matches!(change, Change::Modified { columns, .. } if columns.iter().all(|c| MEDIA_STATISTICS.contains(c))) {
        log.notes.push((Owner::Station(change.row().station_id), sync_domains::MEDIA));
    }
}

pub(crate) fn note_log_hour(change: Change<'_, LogHourRow>, log: &mut SaveLog) {
    let owner = Owner::Station(change.row().station_id);
    // Une heure qui apparait, disparait ou change d'etat (chargee) change la liste des voix a preparer.
    if !matches!(change, Change::Modified { columns, .. } if !columns.contains(&"State")) {
        log.notes.push((owner.clone(), sync_domains::VOICE));
    }
    log.notes.push((owner, sync_domains::LOG));
}

pub(crate) fn note_log_entry(change: Change<'_, LogEntryRow>, log: &mut SaveLog) {
    let voice = |r: &LogEntryRow| {
        r.voice_slot_ms.is_some() || r.kind == ItemKind::Voicetrack || r.overlay_file_path.as_ref().is_some_and(|p| !p.is_empty())
    };
    let owner = Owner::Station(change.row().station_id);
    if voice(change.row()) || matches!(change, Change::Modified { before, .. } if voice(before)) {
        log.notes.push((owner.clone(), sync_domains::VOICE));
    }
    log.notes.push((owner, sync_domains::LOG));
}

pub(crate) fn note_server_setting(change: Change<'_, ServerSettingRow>, log: &mut SaveLog) {
    if let Some(code) = setting_station_code(&change.row().key) {
        log.notes.push((Owner::Code(code.to_owned()), sync_domains::SETTINGS));
    }
}

/// Les parents qui portent la station de leurs lignes filles.
macro_rules! owners {
    ($($name:ident: $entity:ident => $owner:ident;)*) => {$(
        pub(crate) fn $name(row: &$entity, log: &mut SaveLog) {
            log.owners.push((Owner::$owner(row.id), row.station_id));
        }
    )*};
}

owners! {
    own_clock: Clock => Clock;
    own_music_template: MusicTemplate => Template;
    own_ad_campaign: AdCampaign => Campaign;
    own_category: Category => Category;
    own_virtual_folder: VirtualFolder => Folder;
}

pub(crate) fn own_station(row: &Station, log: &mut SaveLog) {
    log.owners.push((Owner::Code(row.code.clone()), row.id));
}

/// Apres l'enregistrement : resout les stations et incremente.
pub(crate) async fn saved(ctx: &mut RadioDbContext, log: SaveLog) {
    match resolve(ctx, log).await {
        Ok(changes) => commit(ctx, changes).await,
        Err(error) => tracing::warn!("Synchronisation : stations non resolues : {error}"),
    }
}

async fn resolve(ctx: &mut RadioDbContext, log: SaveLog) -> Result<Changes, DbError> {
    let mut result = Changes::new();
    let known: HashMap<Owner, i32> = log.owners.into_iter().map(|(owner, station)| (fold(owner), station)).collect();
    // D'abord les lignes du meme enregistrement (valeurs gardees pour une ligne supprimee), sinon la base.
    let mut missing: HashMap<&'static str, HashMap<Owner, HashSet<&'static str>>> = HashMap::new();
    for (owner, domain) in log.notes {
        let owner = fold(owner);
        if let Owner::Station(id) = owner {
            result.insert(SyncChange::new(id, domain));
        } else if let Some(id) = known.get(&owner) {
            result.insert(SyncChange::new(*id, domain));
        } else {
            missing
                .entry(table_of(&owner))
                .or_default()
                .entry(owner)
                .or_default()
                .insert(domain);
        }
    }
    for (table, owners) in missing {
        let mut add = |owner: Owner, station: i32| {
            for domain in owners.get(&owner).into_iter().flatten() {
                result.insert(SyncChange::new(station, *domain));
            }
        };
        if table == "Stations" {
            let codes = list(
                owners
                    .keys()
                    .filter_map(|o| if let Owner::Code(c) = o { Some(c.as_str()) } else { None }),
            );
            // La casse du code n'a pas d'importance, SQLite compris (sa comparaison, elle, y est sensible).
            for (code, id) in ctx
                .rows::<(String, i32)>("SELECT `Code`, `Id` FROM `Stations` WHERE UPPER(`Code`) IN ?", &[codes])
                .await?
            {
                add(fold(Owner::Code(code)), id);
            }
        } else {
            let ids = list(owners.keys().filter_map(id_of));
            let owner = owners.keys().next().cloned();
            for (id, station) in ctx
                .rows::<(i32, i32)>(&format!("SELECT `Id`, `StationId` FROM `{table}` WHERE `Id` IN ?"), &[ids])
                .await?
            {
                if let Some(owner) = &owner {
                    add(with_id(owner, id), station);
                }
            }
        }
    }
    Ok(result)
}

fn fold(owner: Owner) -> Owner {
    match owner {
        Owner::Code(code) => Owner::Code(text::upper(&code)),
        owner => owner,
    }
}

fn table_of(owner: &Owner) -> &'static str {
    match owner {
        Owner::Station(_) | Owner::Code(_) => "Stations",
        Owner::Clock(_) => "Clocks",
        Owner::Template(_) => "MusicTemplates",
        Owner::Campaign(_) => "AdCampaigns",
        Owner::Category(_) => "Categories",
        Owner::Folder(_) => "VirtualFolders",
    }
}

fn id_of(owner: &Owner) -> Option<i32> {
    match owner {
        Owner::Station(id) | Owner::Clock(id) | Owner::Template(id) | Owner::Campaign(id) | Owner::Category(id) | Owner::Folder(id) => {
            Some(*id)
        }
        Owner::Code(_) => None,
    }
}

fn with_id(owner: &Owner, id: i32) -> Owner {
    match owner {
        Owner::Station(_) => Owner::Station(id),
        Owner::Clock(_) => Owner::Clock(id),
        Owner::Template(_) => Owner::Template(id),
        Owner::Campaign(_) => Owner::Campaign(id),
        Owner::Category(_) => Owner::Category(id),
        Owner::Folder(_) => Owner::Folder(id),
        Owner::Code(code) => Owner::Code(code.clone()),
    }
}
