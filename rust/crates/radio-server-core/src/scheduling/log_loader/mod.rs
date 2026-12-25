//! Porte de `LogLoader.cs` et `LogLoaderFreeHourOnAir.cs` : les heures planifiees entrent dans la playlist d'antenne.

mod free_hour_on_air;
mod free_hours;
mod hour_load;
mod loading;
mod regeneration;
mod reload;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::ops::{Deref, DerefMut};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::TimeSpan;
use radio_automation::playlist_edit_rules::PlaylistEditContext;
use radio_automation::{EntryTiming, Playlist, PlaylistEntry, PlaylistRow, air_time};
use radio_contracts::{DateTime, IncidentDto, LoadedHourLineDto, TimeZone, free_hour_rules, text};
use radio_server_data::{
    LogEntryRow, LogHourRow, LogList, RadioDb, RadioDbContext, Station, SyncBatch, Tracked, list, params, transaction,
};
use radio_server_encoders::BoxFuture;
use tracing::Instrument;

use super::auto_generation_service::RaiseIncident;
use super::dotnet::hm;
use super::error::Result;
use super::scheduling_mapping as mapping;
use super::scheduling_service::{SchedulingService, StoredHour, TestHook};
use crate::error::CoreError;
use crate::grid_time::find_time_zone;
use crate::support::lock;

pub use free_hour_on_air::{LoadedHourFree, apply_free_hours_offline};
pub use free_hours::{FreeScreen, REALIGN_GUARD, REALIGN_RETRY, project_before_hour};
pub use hour_load::HourLoad;
pub use loading::{DEFAULT_HORIZON, NextHourLoad};
pub use regeneration::{RegenerateRequest, project_hour, studio_holds_the_air};
pub use reload::{RELOAD_LOG_CHANGED, ReloadRequest};

/// Ce que le chargeur demande au magasin de la playlist d'antenne (`PlaylistStore`) : la playlist vivante, et la certitude qu'elle est ecrite en base.
pub trait LoaderPlaylist: Send + Sync {
    fn playlist(&self) -> &Playlist;

    /// Attend que les ecritures differees de la playlist soient en base ; faux si elles n'y sont pas au bout de `timeout`.
    fn flush(&self, timeout: Duration) -> BoxFuture<'_, bool>;
}

/// Nom du studio local qui tient l'antenne maintenant, `None` sinon.
pub type AirHeldBy = Arc<dyn Fn() -> BoxFuture<'static, Result<Option<String>>> + Send + Sync>;

/// Etat du moteur, relu a l'instant ou un geste s'applique.
pub type EditContext = Arc<dyn Fn() -> PlaylistEditContext + Send + Sync>;

/// Charge les heures de log planifiees dans la playlist de l'antenne, dans l'ordre, jusqu'a un horizon. La base est marquee avant l'ajout en playlist : si elle est
/// injoignable, rien n'est charge (pas de doublon possible au prochain passage) et l'antenne continue sur ce qu'elle a deja. Seule la liste principale est chargee ici :
/// les ecrans (listes separees, ADR-0020) sont inseres par leur evenement InsertList, sauf ceux qu'un creneau Ecran a recopies dans l'heure (complement ADR-0011 du
/// 2026-09-30) : leurs lignes arrivent avec l'heure et leur heure d'ecran passe chargee.
///
/// Demarrage a froid en cours d'heure (playlist vide, heure deja entamee) : les lignes dont l'heure planifiee est passee sont sautees (etat 3) pour rejoindre
/// l'horaire, au lieu de rejouer l'heure depuis son debut et de decaler toute la journee.
///
/// Complement ADR-0011 du 2026-09-27 : l'heure est inseree a sa place ([`Playlist::insert_hour`] : apres ce qui la precede, avant ce qui est prevu plus tard), jamais
/// deux fois (etat en base, heure deja presente en playlist, appels serialises : chargement periodique et bouton « Charger l'heure suivante » passent par la meme
/// porte), 15 min a l'avance par defaut pour que l'heure fixe du debut d'heure soit prechargee a temps. Une heure principale vide, jamais retouchee, est regeneree
/// d'apres la grille juste avant son chargement (station creee avant ses horloges).
///
/// Un geste qui ecrit va au bout meme si son appelant l'abandonne (poste deconnecte) : la base et la playlist ne se quittent jamais a moitie.
#[derive(Clone)]
pub struct LogLoader {
    db: RadioDb,
    raise_incident: Option<RaiseIncident>,
    scheduling: Option<SchedulingService>,
    /// Une seule insertion a la fois ; ce qu'il garde ne se lit que sous lui.
    gate: Arc<tokio::sync::Mutex<Memory>>,
    /// Marque heure libre des heures chargees vues dans la playlist, par station : une heure chargee ne se marque plus que par
    /// [`set_loaded_hour_free`](Self::set_loaded_hour_free), qui la tient a jour. Rempli par le chargement (et une seule lecture pour une heure arrivee autrement :
    /// redemarrage, « Charger une heure ») ; retire quand l'heure est rendue (« Vider ») ou ancienne. Lu sans la porte : la garde decide en memoire s'il y a une heure
    /// libre.
    free_known: Arc<Mutex<HashMap<(i32, DateTime), bool>>>,
    /// Heure suivante dont l'ecriture du log a echoue : pas de nouvel essai avant cet instant.
    realign_retry_at: Arc<Mutex<HashMap<(i32, DateTime), DateTime>>>,
    /// Delai d'attente de l'ecriture de la playlist en base apres un rechargement (tests : plus court).
    persist_timeout: Duration,
    before_links: Option<TestHook>,
    before_take: Option<TestHook>,
}

#[derive(Default)]
struct Memory {
    /// Heures vides deja regenerees (ou essayees).
    refill_tried: HashSet<(i32, DateTime)>,
    /// Incidents deja ecrits par station et heure (« Vider » puis retour de l'heure, passages de la garde) : jamais deux fois le meme.
    free_incidents: HashSet<(i32, DateTime, String)>,
}

impl fmt::Debug for LogLoader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogLoader").finish_non_exhaustive()
    }
}

impl LogLoader {
    pub fn new(db: RadioDb) -> Self {
        LogLoader {
            db,
            raise_incident: None,
            scheduling: None,
            gate: Arc::default(),
            free_known: Arc::default(),
            realign_retry_at: Arc::default(),
            persist_timeout: Duration::from_secs(5),
            before_links: None,
            before_take: None,
        }
    }

    /// Incidents du chargement (voice track non enregistree retiree de l'heure) ; sans cela, journal seulement.
    pub fn with_incidents(self, raise: RaiseIncident) -> Self {
        LogLoader {
            raise_incident: Some(raise),
            ..self
        }
    }

    /// Regeneration d'une heure principale vide juste avant son chargement ; sans cela, elle est chargee telle quelle.
    pub fn with_scheduling(self, scheduling: SchedulingService) -> Self {
        LogLoader {
            scheduling: Some(scheduling),
            ..self
        }
    }

    #[doc(hidden)]
    pub fn with_persist_timeout(self, persist_timeout: Duration) -> Self {
        LogLoader { persist_timeout, ..self }
    }

    /// Tests : appele apres la relecture du log, juste avant d'ecrire les liens en attente d'un rechargement.
    #[doc(hidden)]
    pub fn with_before_links(self, hook: TestHook) -> Self {
        LogLoader {
            before_links: Some(hook),
            ..self
        }
    }

    /// Tests de concurrence : appele quand une heure est lue et prete, juste avant d'etre prise.
    #[doc(hidden)]
    pub fn with_before_take(self, hook: TestHook) -> Self {
        LogLoader {
            before_take: Some(hook),
            ..self
        }
    }

    /// [`save_taken_hour`], apres le crochet des tests.
    async fn take_hour(&self, db: &mut RadioDbContext, hour: &mut StoredHour) -> Result<bool> {
        if let Some(hook) = &self.before_take {
            hook().await;
        }
        save_taken_hour(db, hour).await
    }

    fn raise_incidents(&self, incidents: &mut Vec<IncidentDto>) {
        for incident in incidents.drain(..) {
            tracing::warn!("Incident programmation : {}", incident.message);
            // Jamais un echec du geste : la playlist et le log sont deja ecrits.
            if let Some(raise) = &self.raise_incident
                && catch_unwind(AssertUnwindSafe(|| raise(incident))).is_err()
            {
                tracing::warn!("Incident non transmis");
            }
        }
    }

    fn remember_free(&self, station_id: i32, hour: DateTime, is_free: bool) {
        lock(&self.free_known).insert((station_id, hour), is_free);
    }
}

/// Mene un geste au bout meme si l'appelant abandonne : entre la base et la playlist, un arret laisserait une heure marquee chargee mais absente de l'antenne.
pub(crate) async fn to_the_end<T: Send + 'static>(work: impl Future<Output = Result<T>> + Send + 'static) -> Result<T> {
    match tokio::spawn(SyncBatch::inherit(work).in_current_span()).await {
        Ok(result) => result,
        Err(error) => Err(CoreError::Io(io::Error::other(error))),
    }
}

/// Annonce une playlist deja changee sous son verrou ([`Playlist::with`]). Un abonne qui panique n'arrete rien : le log doit encore suivre l'antenne.
fn announce(playlist: &Playlist, hour: DateTime, done: &str) {
    if catch_unwind(AssertUnwindSafe(|| playlist.touch())).is_err() {
        tracing::warn!("Heure {} UTC : {done}, un abonné de la playlist a paniqué", hm(hour));
    }
}

fn programming_incident(at_utc: DateTime, message: String) -> IncidentDto {
    IncidentDto {
        at_utc,
        kind: "programmation".into(),
        message,
        entry_id: None,
        source: "server".into(),
    }
}

pub(crate) async fn time_zone(db: &mut RadioDbContext, station_id: i32) -> Result<TimeZone> {
    let zone = db
        .query::<Station>()
        .filter("`Id` = ?", params![station_id])
        .column::<String>("`TimeZone`")
        .await?;
    Ok(find_time_zone(zone.as_deref()))
}

/// L'heure principale `hour`, avec ses lignes.
async fn main_hour(db: &mut RadioDbContext, station_id: i32, hour: DateTime) -> Result<Option<StoredHour>> {
    let one = "`StationId` = ? AND `LogListId` = 0 AND `HourStartUtc` = ?";
    Ok(StoredHour::first(db.query::<LogHourRow>().filter(one, params![station_id, hour])).await?)
}

/// « 20 h », heure locale.
fn hour_text(hour: DateTime, tz: TimeZone) -> String {
    format!("{} h", hour.in_zone(tz).naive().format("%H"))
}

/// Temps d'antenne d'une ligne de log ; la duree du fichier quand il est inconnu.
fn line_ms(r: &LogEntryRow) -> i32 {
    if r.air_length_ms > 0 { r.air_length_ms } else { r.duration_ms }
}

fn is_soft_or_hard(e: &PlaylistEntry) -> bool {
    e.timing != EntryTiming::Normal
}

fn clear_time(e: &mut PlaylistEntry) {
    e.timing = EntryTiming::Normal;
    e.fixed_time_utc = None;
}

/// Nombre de lignes passees a l'instant `at` : celles dont la suivante aurait deja du commencer (la derniere : dont la fin est passee).
fn passed<R: Deref<Target = LogEntryRow>>(rows: &[R], at: DateTime) -> usize {
    let lines: Vec<(DateTime, i32)> = rows.iter().map(|r| (r.scheduled_at_utc, line_ms(r))).collect();
    free_hour_rules::expired_count(&lines, at)
}

/// Une ligne de log et la ligne de playlist qu'elle devient.
#[derive(Debug, Clone)]
pub struct LoadedLine {
    /// Rang de la ligne de log dans l'heure.
    pub row: usize,
    pub entry: PlaylistEntry,
}

/// Codes des ecrans recopies dans une heure, par liste.
type ScreenCodes = HashMap<i32, String>;

fn screen_ids<'a>(rows: impl IntoIterator<Item = &'a LogEntryRow>) -> Vec<i32> {
    let mut seen = HashSet::new();
    rows.into_iter()
        .filter_map(|r| r.screen_list_id)
        .filter(|id| seen.insert(*id))
        .collect()
}

async fn screen_codes(db: &mut RadioDbContext, station_id: i32, ids: &[i32]) -> Result<ScreenCodes> {
    if ids.is_empty() {
        return Ok(ScreenCodes::new());
    }
    let of_lists = db
        .query::<LogList>()
        .filter("`StationId` = ? AND `Id` IN ?", params![station_id, list(ids)]);
    Ok(of_lists.columns::<(i32, String)>("`Id`, `Code`").await?.into_iter().collect())
}

/// Ligne de log vers ligne de playlist ; un ecran recopie dans l'heure porte le code de sa liste en note (comme l'action InsertList).
fn to_entry(r: &LogEntryRow, hour_start_utc: DateTime, codes: &ScreenCodes, id: i64) -> PlaylistEntry {
    let mut e = mapping::to_hour_playlist_entry(r, hour_start_utc, id);
    if let Some(code) = r.screen_list_id.and_then(|list| codes.get(&list)) {
        e.note = Some(code.clone());
    }
    e
}

/// Lignes de playlist des lignes de log `rows`, identifiants attribues a l'insertion.
fn to_lines<R: Deref<Target = LogEntryRow>>(rows: &[R], hour_start_utc: DateTime, codes: &ScreenCodes) -> Vec<LoadedLine> {
    let line = |(row, r): (usize, &R)| LoadedLine {
        row,
        entry: to_entry(r, hour_start_utc, codes, 0),
    };
    rows.iter().enumerate().map(line).collect()
}

/// Ecrit le chargement de l'heure `hour` (etat de l'heure et de ses lignes deja poses) d'un seul tenant, et seulement si l'heure est encore telle qu'elle a ete lue.
/// Une edition du LOG passee entre la lecture et ici (chaque edition augmente la version, `claim_hour`) fait rendre faux : rien n'est ecrit, rien ne doit entrer dans la
/// playlist, l'heure sera relue au tour suivant. Si l'ecriture des lignes echoue, tout est annule (l'heure reste a son etat d'avant, rechargee au tour suivant) :
/// l'appelant n'a encore rien change dans la playlist. Une edition qui commence apres la validation trouve l'etat 1 et est refusee.
async fn save_taken_hour(db: &mut RadioDbContext, hour: &mut StoredHour) -> Result<bool> {
    let read = hour.hour.original();
    let (id, state, version) = (read.id, read.state, read.version);
    let saved = transaction!(db, {
        let as_read = "`Id` = ? AND `State` = ? AND `Version` = ?";
        let taken = db
            .query::<LogHourRow>()
            .filter(as_read, params![id, state, version])
            .update("`State` = 1", params![])
            .await?;
        if taken != 1 {
            return Ok(None);
        }
        let mut copy = hour.clone();
        let mut save = db.save();
        copy.stage(&mut save);
        save.commit().await?;
        Ok::<_, CoreError>(Some(copy))
    })?;
    let taken = saved.is_some();
    match saved {
        Some(saved) => *hour = saved,
        None => tracing::info!(
            "Heure {} UTC (liste {}) modifiee depuis sa lecture : pas chargee cette fois",
            hm(hour.hour.hour_start_utc),
            hour.hour.log_list_id
        ),
    }
    Ok(taken)
}

/// Heures des ecrans integres dans l'heure chargee : chargees a leur tour (etat 1), chaque ligne reliee a la ligne de playlist de sa copie (meme ordre ; une copie
/// sautee au demarrage a froid l'est aussi) — l'as-run remonte a la liste de l'ecran, comme apres InsertList. `main_rows` : les lignes de l'heure, dans l'ordre.
async fn loaded_screens(
    db: &mut RadioDbContext,
    station_id: i32,
    hour_start_utc: DateTime,
    main_rows: &[&LogEntryRow],
    screen_ids: &[i32],
) -> Result<Vec<StoredHour>> {
    if screen_ids.is_empty() {
        return Ok(Vec::new());
    }
    let of_hour = "`StationId` = ? AND `HourStartUtc` = ? AND `LogListId` IN ?";
    let of_hour = db
        .query::<LogHourRow>()
        .filter(of_hour, params![station_id, hour_start_utc, list(screen_ids)]);
    let mut screens = StoredHour::list(of_hour).await?;
    for screen in &mut screens {
        screen.hour.state = 1;
        let list_id = screen.hour.log_list_id;
        let copies = main_rows.iter().filter(|r| r.screen_list_id == Some(list_id));
        for (own, copy) in screen.lines.iter_mut().zip(copies) {
            own.state = copy.state;
            own.playlist_entry_id = copy.playlist_entry_id;
        }
    }
    Ok(screens)
}

/// Ecrit une heure et celles de ses ecrans, ensemble.
async fn save_hours<'a>(db: &'a mut RadioDbContext, hours: impl IntoIterator<Item = &'a mut StoredHour>) -> Result<()> {
    let mut save = db.save();
    for hour in hours {
        hour.stage(&mut save);
    }
    save.commit().await?;
    Ok(())
}

/// Relie les lignes de `hour` a la playlist (identifiants deja poses) et marque ses ecrans charges, une fois l'heure dans la playlist : un echec ne defait rien.
async fn save_playlist_ids(db: &mut RadioDbContext, station_id: i32, hour: &mut StoredHour) {
    let start = hour.hour.hour_start_utc;
    let result = async {
        let rows: Vec<&LogEntryRow> = hour.lines.iter().map(|r| &**r).collect();
        let mut screens = loaded_screens(db, station_id, start, &rows, &screen_ids(rows.iter().copied())).await?;
        save_hours(db, std::iter::once(hour).chain(&mut screens)).await
    };
    if let Err(error) = result.await {
        tracing::warn!("Identifiants de playlist non enregistres pour l'heure {} UTC : {error}", hm(start));
    }
}

/// Heure libre : ses heures fixes et souples internes (lignes de position 1 et plus) sont retirees, pour que rien ne la coupe ; sa premiere ligne garde son top. Deja
/// fait au marquage ([`SchedulingService::set_hour_free`]), refait ici par securite (import, ecran recopie) ; vaut aussi pour une heure que le secours charge.
pub fn strip_free_hour_times<R: Deref<Target = LogEntryRow>>(rows: &[R], lines: &mut [LoadedLine]) {
    for line in lines {
        if rows[line.row].position >= 1 {
            clear_time(&mut line.entry);
        }
    }
}

/// Retire les emplacements voice track encore vides des lignes a charger (complement ADR-0014 du 2026-11-02) : ligne de log en etat 3 (sautee) avec une note, heure fixe
/// ou souple de l'emplacement (ou top implicite d'une premiere ligne) passee a la ligne suivante quand elle enchaine, departs prevus des lignes suivantes avances de la
/// duree nominale jusqu'a la prochaine heure imposee, un incident par emplacement. Jamais diffuses : le moteur ne voit que des lignes jouables, l'heure enchaine sans
/// trou. Pur : ni base, ni playlist.
pub fn drop_empty_voice_slots<R: DerefMut<Target = LogEntryRow>>(
    rows: &mut [R],
    lines: Vec<LoadedLine>,
    tz: TimeZone,
    now_utc: DateTime,
    incidents: &mut Vec<IncidentDto>,
) -> Vec<LoadedLine> {
    let mut kept = Vec::with_capacity(lines.len());
    // Heure imposee d'un emplacement retire, pour la ligne suivante.
    let mut carried = None;
    // Temps d'antenne retire depuis la derniere heure imposee.
    let mut shift_ms = 0i64;
    for mut line in lines {
        let e = &mut line.entry;
        if rows[line.row].is_empty_voice_slot() {
            if is_soft_or_hard(e) {
                carried = Some((e.timing, e.fixed_time_utc));
            }
            incidents.push(IncidentDto {
                kind: "voicetrack".into(),
                ..programming_incident(now_utc, missing_voice_message(line.row, rows, tz))
            });
            let r = &mut rows[line.row];
            shift_ms += i64::from(if r.air_length_ms > 0 {
                r.air_length_ms
            } else {
                r.voice_slot_ms.unwrap_or(0)
            });
            r.state = 3;
            r.note = Some("voice track non enregistrée : retirée au chargement de l'heure".into());
            continue;
        }
        if is_soft_or_hard(e) {
            shift_ms = 0; // sa propre heure imposee recale la suite
        } else if let Some((timing, at)) = carried {
            // Elle part a la place et a l'heure de l'emplacement retire ; la suite reste avancee d'autant.
            e.timing = timing;
            e.fixed_time_utc = at;
        }
        carried = None;
        if shift_ms > 0 {
            e.scheduled_at_utc = e.scheduled_at_utc.map(|at| at.add_ms(-shift_ms));
        }
        kept.push(line);
    }
    kept
}

/// « voice track non enregistrée : 07:12, après « Titre » (VT après le titre 2) » ; en tete d'heure : « …, avant « Titre » ». `slot` : rang de l'emplacement.
pub fn missing_voice_message<R: Deref<Target = LogEntryRow>>(slot: usize, rows: &[R], tz: TimeZone) -> String {
    let empty: &LogEntryRow = &rows[slot];
    let audible = |x: &&LogEntryRow| !x.is_empty_voice_slot() && !air_time::is_command(x.kind, Some(&x.file_path));
    let others = || rows.iter().map(|r| &**r).filter(audible);
    let previous = others().filter(|x| x.position < empty.position).max_by_key(|x| x.position);
    let next = others().filter(|x| x.position > empty.position).min_by_key(|x| x.position);
    let place = match (previous, next) {
        (Some(x), _) => format!("après « {} »", x.title),
        (None, Some(x)) => format!("avant « {} »", x.title),
        (None, None) => "heure sans autre élément".to_owned(),
    };
    let label = empty
        .source_label
        .as_deref()
        .filter(|l| !text::is_blank(Some(l)))
        .map(|l| format!(" ({l})"))
        .unwrap_or_default();
    format!(
        "voice track non enregistrée : {}, {place}{label}",
        hm(empty.scheduled_at_utc.in_zone(tz))
    )
}

/// Ligne de la playlist telle que l'operateur la lit dans un apercu : son depart projete, sinon reel, sinon prevu.
fn playlist_line(e: &PlaylistEntry, starts: &HashMap<i64, DateTime>, reason: Option<&str>) -> LoadedHourLineDto {
    LoadedHourLineDto {
        playlist_entry_id: Some(e.id),
        kind: e.kind,
        title: e.title.clone(),
        artist: e.artist.clone(),
        start_utc: starts.get(&e.id).copied().or(e.started_at_utc).or(e.scheduled_at_utc),
        air_length_ms: air_ms(e),
        reason: reason.map(str::to_owned),
    }
}

/// Temps d'antenne d'une ligne de playlist.
fn air_ms(e: &PlaylistEntry) -> i32 {
    (e.air_length().ticks() / TimeSpan::TICKS_PER_MILLISECOND) as i32
}

/// Heures dont une ligne est a l'antenne ou en attente, sans doublon.
fn hours_to_come<E: PlaylistRow>(list: &[E]) -> HashSet<DateTime> {
    let hour = |e: &PlaylistEntry| {
        e.log_hour_utc
            .filter(|_| e.is_pending() || e.status == radio_automation::EntryStatus::Playing)
    };
    list.iter().filter_map(|e| e.read(hour)).collect()
}

/// Celles de `hours` qui sont des heures libres.
async fn free_among(db: &mut RadioDbContext, station_id: i32, hours: &HashSet<DateTime>) -> Result<HashSet<DateTime>> {
    if hours.is_empty() {
        return Ok(HashSet::new());
    }
    let free = "`StationId` = ? AND `LogListId` = 0 AND `IsFree` AND `HourStartUtc` IN ?";
    let free = db
        .query::<LogHourRow>()
        .filter(free, params![station_id, list(hours.iter().copied())]);
    Ok(free.columns::<DateTime>("`HourStartUtc`").await?.into_iter().collect())
}

/// Heure libre placee avant l'heure `hour` dont une ligne est encore a l'antenne ou en attente dans la playlist (la plus recente), `None` sinon.
async fn free_hour_still_on_air(
    db: &mut RadioDbContext,
    station_id: i32,
    playlist: &[PlaylistEntry],
    hour: DateTime,
) -> Result<Option<DateTime>> {
    let mut before = hours_to_come(playlist);
    before.retain(|h| *h < hour);
    Ok(free_among(db, station_id, &before).await?.into_iter().max())
}

fn plain_rows(rows: &[Tracked<LogEntryRow>]) -> Vec<LogEntryRow> {
    rows.iter().map(|r| (**r).clone()).collect()
}
