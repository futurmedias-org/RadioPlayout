//! Editeur de log : une heure planifiee se modifie d'un seul tenant ; heure prise, lignes reecrites, conflits recalcules, copies des ecrans a jour.

use std::collections::HashSet;

use radio_audio::TimeSpan;
use radio_automation::{EntryStatus, EntryTiming, PlaylistEntry};
use radio_contracts::{
    ClockDto, ClockSlotDto, ClockSlotKind, ConflictSeverity, CuePointsDto, DateTime, GridAssignmentDto, ItemKind, LogHourDto,
    PickSourceDto, ScheduleConflictDto, ScheduleConflictKind, TimeZone, clock_conditions, free_hour_rules, loaded_hour_reload,
    schedule_conflict_text, screen_blocks,
};
use radio_server_data::{
    Category, ClockSlot, LogEntryRow, LogHourRow, MediaItem, PickSource, RadioDbContext, Tracked, TransactionError, VoiceOverlayColumns,
    hash_path, list, params, transaction,
};

use super::SchedulingService;
use super::generation::{Context, Scope};
use super::screens::{
    MAIN, SCREEN_LINE_NOTE_DETAIL, SCREEN_REMOVED_NOTE_DETAIL, apply_integration, integrated_lists, is_timing_conflict, load_screens,
    retime_main_hours,
};
use super::stored_hour::StoredHour;
use crate::error::CoreError;
use crate::grid_time::floor_hour;
use crate::scheduling::catalog::Candidate;
use crate::scheduling::dotnet::{DotnetRandom, dm, hm, hms, invariant_day_hms, universal};
use crate::scheduling::error::{Result, SchedulingError};
use crate::scheduling::loaded_hour_reconciliation::{dropped_ids, frozen_ids};
use crate::scheduling::log_generator::{HOUR_MS, HourTiming, PlannedEntry};
use crate::scheduling::log_hour_exchange;
use crate::scheduling::rotation_selector::{PickOutcome, PickRequest, RotationSelector, day_at};
use crate::scheduling::scheduling_mapping as mapping;
use crate::scheduling::screen_reservation::{ScreenPlan, screen_integration, screen_timeline};

/// Heure libre deja chargee : son log ne se retouche plus.
const LOADED_FREE_HOUR: &str = "Cette heure libre est déjà chargée dans la playlist d'antenne : elle passe en entier telle qu'elle est. Retouchez-la dans la playlist d'antenne.";

/// Qui modifie le log, et depuis quel poste (audit ADR-0031) ; `None` = « opérateur ».
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Author<'a> {
    pub by: Option<&'a str>,
    pub from: Option<&'a str>,
}

impl<'a> Author<'a> {
    pub fn new(by: &'a str, from: Option<&'a str>) -> Self {
        Author { by: Some(by), from }
    }

    pub(super) fn name(&self) -> &'a str {
        self.by.unwrap_or("opérateur")
    }
}

/// Edition du log d'une heure deja chargee dans la playlist d'antenne (contrat 1.35, complement ADR-0011 du 2026-11-17) : seules les routes du log la donnent (jamais
/// l'agent, l'import, les voix ni le retrait d'un ecran), avec une copie de la playlist de ce serveur et l'instant. La playlist d'antenne ne change pas :
/// « Recharger l'heure » y applique le log.
#[derive(Debug, Clone, Default)]
pub struct LoadedHourEdit {
    /// `None` : la station ne tourne pas ici.
    pub playlist: Option<Vec<PlaylistEntry>>,
    pub now_utc: DateTime,
    /// Suppression dans la mediatheque, qui ne touche que les lignes ajoutees au log depuis le chargement (etat 0), jamais ce que la playlist joue deja.
    pub not_loaded_rows_only: bool,
}

impl LoadedHourEdit {
    pub const NO_VOICE: &str = "Heure déjà chargée : les voix ne se posent pas dans son LOG. Posez-la dans la playlist d'antenne.";
    pub const FROZEN: &str = "Cette ligne est déjà préparée à l'antenne (préchargée, ou elle part dans quelques secondes) : elle ne se modifie plus dans le LOG. Modifiez-la dans la playlist d'antenne.";

    pub fn new(playlist: Option<Vec<PlaylistEntry>>, now_utc: DateTime) -> Self {
        LoadedHourEdit {
            playlist,
            now_utc,
            not_loaded_rows_only: false,
        }
    }

    fn status_of(&self, id: i64) -> Option<EntryStatus> {
        self.playlist.as_ref()?.iter().find(|e| e.id == id).map(|e| e.status)
    }
}

/// L'heure qu'une edition vise.
#[derive(Debug, Clone, Copy)]
pub(super) enum EditTarget {
    /// L'heure de cette ligne, qui est la ligne visee.
    Entry(i64),
    Hour {
        hour_start_utc: DateTime,
        log_list_id: i32,
    },
}

/// Une edition ([`SchedulingService::edit`]).
#[derive(Clone, Copy)]
pub(super) struct EditRequest<'a> {
    pub target: EditTarget,
    pub author: Author<'a>,
    /// Version lue par le poste, 409 si elle a change.
    pub expected_version: Option<i32>,
    /// Geste fait depuis l'heure principale sur un de ses ecrans (retrait d'un spot ou de l'ecran) : l'heure principale est prise meme si l'ecran n'y est pas
    /// integre, et passe « modifiée à la main » elle aussi.
    pub from_main_hour: bool,
    pub loaded: Option<&'a LoadedHourEdit>,
}

impl<'a> EditRequest<'a> {
    pub fn new(target: EditTarget, author: Author<'a>) -> Self {
        EditRequest {
            target,
            author,
            expected_version: None,
            from_main_hour: false,
            loaded: None,
        }
    }
}

/// Une heure en cours de modification.
pub(super) struct Edit<'a> {
    pub db: &'a mut RadioDbContext,
    pub ctx: &'a mut Context,
    pub hour: &'a mut Tracked<LogHourRow>,
    /// Lignes en base.
    pub rows: &'a [Tracked<LogEntryRow>],
    /// Les lignes a ecrire, dans l'ordre.
    pub list: &'a mut Vec<PlannedEntry>,
    /// Rang de la ligne visee ([`EditTarget::Entry`]), 0 sinon.
    pub index: usize,
    /// Instant ecrit dans l'audit.
    pub now_utc: DateTime,
}

impl Edit<'_> {
    /// Tirage dans une source, aux regles de la station, pour la ligne qui part a `at`.
    pub fn draw(
        &mut self,
        source: &PickSource,
        at: DateTime,
        previous: Option<&Candidate>,
        exclude: Option<i64>,
        rng: &mut DotnetRandom,
    ) -> PickOutcome {
        let g = &mut self.ctx.generation;
        let mut selector = RotationSelector {
            catalog: &mut g.catalog,
            history: &g.history,
            rules: &g.rules,
            category_rules: &g.category_rules,
            rng,
        };
        selector.pick(&PickRequest {
            previous,
            exclude_item_id: exclude,
            ..PickRequest::new(source, at, at.in_zone(g.time_zone))
        })
    }

    /// Source ou retirer une ligne de ce creneau : celle du creneau titre ou remplissage, celle du cas retenu d'une condition, sinon une categorie.
    pub async fn slot_source(&mut self, slot_id: i32, category: Option<i32>) -> Result<PickSource> {
        let slot = self.db.query::<ClockSlot>().filter("`Id` = ?", params![slot_id]).first().await?;
        let mut source = PickSource::default();
        match slot {
            Some(slot) if matches!(slot.kind, ClockSlotKind::Pick | ClockSlotKind::Fill) => source = slot.source,
            Some(slot) if slot.kind == ClockSlotKind::Condition => {
                source = condition_source(self.db, &slot, self.hour.hour_start_utc, self.ctx)
                    .await?
                    .unwrap_or_default();
            }
            _ => {}
        }
        Ok(if source.is_empty() { category_source(category) } else { source })
    }

    /// Une ligne ordinaire du catalogue ; refus : element inconnu, ou voix dans une heure chargee.
    fn line(&self, media_id: i64) -> Result<PlannedEntry> {
        let c = self.ctx.generation.catalog.by_id(media_id);
        let c = c.ok_or_else(|| CoreError::argument(format!("Élément #{media_id} introuvable, désactivé ou en doublon")))?;
        self.not_a_voice(PlannedEntry::from_candidate(c))
    }

    fn not_a_voice(&self, e: PlannedEntry) -> Result<PlannedEntry> {
        if self.hour.state == 1 && e.kind == ItemKind::Voicetrack {
            return Err(CoreError::invalid(LoadedHourEdit::NO_VOICE));
        }
        Ok(e)
    }
}

/// Ce qu'une edition change dans les lignes d'une heure. MariaDB peut rejouer la transaction : `apply` repart alors des lignes relues.
pub(super) trait Mutation: Send {
    type Error: TransactionError + From<SchedulingError> + Send;

    fn apply(&mut self, edit: &mut Edit<'_>) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

/// Une modification sans lecture de la base.
struct Lines<F>(F);

impl<F: FnMut(&mut Edit<'_>) -> Result<(), SchedulingError> + Send> Mutation for Lines<F> {
    type Error = SchedulingError;

    async fn apply(&mut self, edit: &mut Edit<'_>) -> Result<(), SchedulingError> {
        (self.0)(edit)
    }
}

pub(super) fn lines(change: impl FnMut(&mut Edit<'_>) -> Result<(), SchedulingError> + Send) -> impl Mutation<Error = SchedulingError> {
    Lines(change)
}

/// « Remplacer » : par un element precis, ou par un nouveau tirage dans la source du creneau.
struct Replace {
    media_item_id: Option<i64>,
    seed: Option<i32>,
}

impl Mutation for Replace {
    type Error = SchedulingError;

    async fn apply(&mut self, edit: &mut Edit<'_>) -> Result<(), SchedulingError> {
        let index = edit.index;
        let old = edit.list[index].clone();
        if let Some(c) = &old.candidate {
            edit.ctx.generation.history.forget(c, old.scheduled_at_utc);
        }
        let (new, note) = match self.media_item_id {
            Some(id) => (edit.line(id)?, "remplacé à la main".to_owned()),
            None => {
                let source = match old.clock_slot_id {
                    Some(slot) => edit.slot_source(slot, old.category_id).await?,
                    None => category_source(old.category_id),
                };
                let previous = index.checked_sub(1).and_then(|i| edit.list[i].candidate.clone());
                let mut rng = DotnetRandom::with_seed(self.seed);
                let outcome = edit.draw(&source, old.scheduled_at_utc, previous.as_deref(), old.media_item_id, &mut rng);
                let Some(item) = outcome.item else {
                    return Err(CoreError::invalid(format!("Aucun remplaçant : {}", outcome.failure.unwrap_or_default())).into());
                };
                let note = match outcome.relaxed_rules.filter(|_| outcome.relax_level > 0) {
                    Some(rules) => format!("remplacé : {rules}"),
                    None => "remplacé".to_owned(),
                };
                (edit.not_a_voice(PlannedEntry::from_candidate(&item))?, note)
            }
        };
        edit.list[index] = PlannedEntry {
            timing: old.timing,
            fixed_time_utc: old.fixed_time_utc,
            clock_slot_id: old.clock_slot_id,
            source_label: old.source_label,
            // La voix posee etait calee sur l'ancien titre (complement ADR-0014 du 2026-10-01) : elle ne suit pas le remplacant.
            note: Some(if old.overlay.is_some() {
                note + " · voix posée retirée"
            } else {
                note
            }),
            ..new
        };
        // Emplacement voice track remplace : son precedent retrouve ses marqueurs.
        PlannedEntry::restore_revised(edit.list, old.voice_slot_revision.as_ref());
        Ok(())
    }
}

pub(super) fn category_source(category_id: Option<i32>) -> PickSource {
    PickSource {
        category_id,
        ..PickSource::default()
    }
}

/// Retire la ligne d'indice `index` (« Retirer », une ligne ou plusieurs) : un emplacement voice track rempli rend ses marqueurs a son precedent ; une heure fixe
/// portee par la ligne retiree passe a la suivante (si elle n'en a pas) : le repere de l'horloge ne disparait pas.
pub(super) fn remove_line(list: &mut Vec<PlannedEntry>, index: usize) -> PlannedEntry {
    let removed = list.remove(index);
    PlannedEntry::restore_revised(list, removed.voice_slot_revision.as_ref());
    hand_time_over(list, index, removed.timing, removed.fixed_time_utc);
    removed
}

/// L'heure fixe ou souple d'une ligne qui quitte sa place passe a la ligne d'indice `index`, si elle n'en a pas. Vrai si elle est passee.
pub(super) fn hand_time_over(list: &mut [PlannedEntry], index: usize, timing: EntryTiming, fixed_time_utc: Option<DateTime>) -> bool {
    match list.get_mut(index) {
        Some(next) if timing != EntryTiming::Normal && next.timing == EntryTiming::Normal => {
            next.timing = timing;
            next.fixed_time_utc = fixed_time_utc;
            true
        }
        _ => false,
    }
}

/// Position d'insertion ramenee au bord d'un ecran integre si elle tombe au milieu de ses lignes (un groupe d'ecran reste d'un seul tenant) : apres lui par defaut
/// (insertion, ligne qui descend), avant lui pour une ligne qui remonte (`before` : « Monter » la ligne qui suit un ecran la fait passer devant lui au lieu de la
/// laisser sur place).
fn outside_screen(list: &[PlannedEntry], position: i32, before: bool) -> usize {
    screen_blocks::snap(list, position.clamp(0, list.len() as i32) as usize, |e| e.screen_list_id, before)
}

/// Heure libre : heures fixes et souples des lignes d'indice 1 et plus retirees (la premiere garde son top).
pub(super) fn strip_free_hour_times(list: &mut [PlannedEntry]) {
    for e in list.iter_mut().skip(1) {
        e.timing = EntryTiming::Normal;
        e.fixed_time_utc = None;
    }
}

/// Duree d'une heure libre : au-dela de 60:00 ce n'est pas un defaut, elle passera en entier. Le conflit « heure trop longue » devient une information qui dit quand
/// l'heure suivante reprendra (heure locale de la station) ; une heure libre plus courte garde son conflit (le top suivant part a son heure).
pub(crate) fn free_hour_duration(hour_start_utc: DateTime, planned_ms: i32, conflicts: &mut Vec<ScheduleConflictDto>, tz: TimeZone) {
    let kind = ScheduleConflictKind::HourOverrun;
    conflicts.retain(|c| c.kind != kind);
    if planned_ms <= HOUR_MS {
        return;
    }
    let length = chrono::TimeDelta::milliseconds(planned_ms.into());
    let resume = hms((hour_start_utc + length).in_zone(tz));
    conflicts.push(ScheduleConflictDto {
        kind,
        severity: ConflictSeverity::Info,
        hour_start_utc,
        position: None,
        message: free_hour_rules::overrun(length, &resume),
        advice: Some(free_hour_rules::OVERRUN_ADVICE.to_owned()),
        detail: Some(format!(
            "heure libre · planifié {} · cible 60:00 · fin prévue à {resume}",
            free_hour_rules::length(length)
        )),
    });
}

/// Note d'information d'une edition a la main.
pub(crate) fn manual_note(hour_start_utc: DateTime, message: String, detail: String) -> ScheduleConflictDto {
    let (kind, severity) = (ScheduleConflictKind::ManualEdit, ConflictSeverity::Info);
    ScheduleConflictDto {
        kind,
        severity,
        hour_start_utc,
        position: None,
        message,
        advice: Some(schedule_conflict_text::default_advice(kind, Some(severity))),
        detail: Some(detail),
    }
}

/// Source du cas « titre tiré » qu'un creneau Condition a retenu pour l'heure (complement ADR-0011 du 2026-11-11) : « Remplacer » une ligne venue d'un tel cas tire
/// dans la meme source, filtres compris, comme pour un creneau Titre ordinaire. Le creneau n'existe encore que si l'horloge n'a pas ete enregistree depuis la
/// generation (ses creneaux sont recrees a chaque enregistrement) : le jugement rejoue ici est donc celui de la generation. `None` si le cas retenu n'est pas un
/// tirage (element fixe, rien, condition abimee) : l'appelant se replie sur la categorie de la ligne.
async fn condition_source(
    db: &mut RadioDbContext,
    slot: &ClockSlot,
    hour_start_utc: DateTime,
    ctx: &Context,
) -> Result<Option<PickSource>> {
    let slots = db
        .query::<ClockSlot>()
        .filter("`ClockId` = ?", params![slot.clock_id])
        .order_by("`Position`")
        .to_list()
        .await?;
    let Some(index) = slots.iter().position(|s| s.id == slot.id) else {
        return Ok(None);
    };
    let dtos: Vec<ClockSlotDto> = slots.iter().map(mapping::clock_slot_dto).collect();
    let judged = clock_conditions::resolve(&dtos, hour_start_utc, ctx.time_zone(), ctx.target_ms);
    let Some(branch) = judged[index].as_ref().and_then(|j| usize::try_from(j.branch).ok()) else {
        return Ok(None);
    };
    let mut branches: Vec<_> = slots[index].branches.iter().collect();
    branches.sort_by_key(|b| b.position);
    let chosen = branches
        .get(branch)
        .filter(|b| b.kind == Some(ClockSlotKind::Pick) && !b.source.is_empty());
    Ok(chosen.map(|b| b.source.clone()))
}

/// Quelle heure une edition peut prendre ([`claim_hour`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HourClaim {
    /// Heure planifiee : etat 0, ou 2 (heure d'ecran integree). Toute edition, sauf celle d'une heure chargee par les routes du log. La version lue, si elle compte.
    Planned(Option<i32>),
    /// Heure chargee dans la playlist d'antenne (routes du log seulement, [`LoadedHourEdit`]) : etat 1, liste principale, pas une heure libre, et la version lue
    /// obligatoire (une edition sur une lecture perimee est refusee).
    Loaded(i32),
}

/// Prend une heure de log pour une edition, dans la transaction ouverte (complement ADR-0026 du 2026-11-17), par une seule mise a jour conditionnelle qui augmente sa
/// version :
///
/// - [`HourClaim::Planned`] : etat 0 ou 2 (et la version attendue), jamais 1 (chargee). Le chargeur passe l'heure a l'etat 1 par sa propre mise a jour conditionnelle :
///   s'il l'a fait avant, rien n'est pris et l'edition est refusee ; s'il l'a lue avant cette prise, la version a change et il ne la charge pas (il la relit au tour
///   suivant) ; sinon il attend la fin de la transaction (verrou SQLite, verrou de ligne MariaDB) ;
/// - [`HourClaim::Loaded`] : etat 1, liste principale, pas libre, a la version attendue.
///
/// Rend faux si aucune ligne n'est prise. Reutilisable par toute ecriture d'une heure.
pub async fn claim_hour(db: &mut RadioDbContext, hour_id: i64, claim: HourClaim) -> Result<bool> {
    let query = db.query::<LogHourRow>().filter("`Id` = ?", params![hour_id]);
    let query = match claim {
        HourClaim::Planned(version) => query
            .filter("`State` IN (0, ?)", params![screen_integration::INTEGRATED_STATE])
            .filter_if(version.is_some(), "`Version` = ?", params![version]),
        HourClaim::Loaded(version) => query.filter(
            "`State` = 1 AND `LogListId` = 0 AND NOT `IsFree` AND `Version` = ?",
            params![version],
        ),
    };
    Ok(query.update("`Version` = `Version` + 1", params![]).await? == 1)
}

/// [`claim_hour`], ou le refus (409) qui dit pourquoi : heure chargee entre-temps, ou modifiee depuis la lecture du poste.
pub(crate) async fn claim_or_refuse(db: &mut RadioDbContext, hour_id: i64, what: &str, claim: HourClaim) -> Result<()> {
    if claim_hour(db, hour_id, claim).await? {
        return Ok(());
    }
    let now = db
        .query::<LogHourRow>()
        .filter("`Id` = ?", params![hour_id])
        .column::<(i32, i32)>("`State`, `Version`")
        .await?;
    let (state, version) = now.ok_or_else(|| CoreError::argument(format!("{what} n'existe plus : relisez le LOG.")))?;
    if state == 1 && matches!(claim, HourClaim::Planned(_)) {
        return Err(CoreError::invalid(format!(
            "{what} vient d'être chargée dans la playlist d'antenne : rien n'a été modifié ici, modifiez la playlist (écran Antenne)."
        )));
    }
    Err(CoreError::invalid(format!(
        "{what} a été modifiée entre-temps (version {version}) : relisez-la, puis recommencez."
    )))
}

fn already_loaded(hour_start_utc: DateTime) -> CoreError {
    CoreError::invalid(format!(
        "L'heure {} est déjà chargée dans la playlist : modifiez la playlist.",
        universal(hour_start_utc)
    ))
}

/// Le log d'une heure chargee se modifie-t-il ici ? Refus : heure chargee sans `loaded` (agent, import…), autre liste que la principale, heure libre, heure qui suit
/// une heure libre encore a l'antenne (la garde de recalage lit les heures prevues de son log) ; ligne visee sautee, deja passee, a l'antenne ou figee (meme regle
/// que l'ancre du rechargement), ou voix.
async fn check_loaded_edit(
    db: &mut RadioDbContext,
    stored: &StoredHour,
    loaded: Option<&LoadedHourEdit>,
    target: Option<&LogEntryRow>,
) -> Result<()> {
    let hour = &stored.hour;
    if hour.state != 1 {
        return Ok(());
    }
    let Some(loaded) = loaded.filter(|_| hour.log_list_id == MAIN) else {
        return Err(already_loaded(hour.hour_start_utc));
    };
    if hour.is_free {
        return Err(CoreError::invalid(LOADED_FREE_HOUR));
    }
    if loaded.not_loaded_rows_only {
        return Ok(());
    }
    if let Some(playlist) = &loaded.playlist {
        let to_come = playlist.iter().filter(|e| e.is_pending() || e.status == EntryStatus::Playing);
        let before: HashSet<DateTime> = to_come
            .filter_map(|e| e.log_hour_utc)
            .filter(|h| *h < hour.hour_start_utc)
            .collect();
        let free = db.query::<LogHourRow>().filter(
            "`StationId` = ? AND `LogListId` = 0 AND `IsFree` AND `HourStartUtc` IN ?",
            params![hour.station_id, list(before.iter().copied())],
        );
        if !before.is_empty() && free.any().await? {
            return Err(CoreError::invalid(
                "L'heure libre qui précède est encore à l'antenne : cette heure reprendra à sa fin, calée sur l'heure. Son LOG se modifie une fois l'heure libre terminée.",
            ));
        }
    }
    let Some(target) = target else { return Ok(()) };
    if target.state == 3 {
        return Err(CoreError::invalid(
            "Cette ligne n'est pas passée à l'antenne (sautée ou trop tardive) : elle ne se modifie plus.",
        ));
    }
    let on_playlist = target.playlist_entry_id.filter(|_| target.state == 1);
    match on_playlist.and_then(|id| loaded.status_of(id)) {
        None | Some(EntryStatus::Queued | EntryStatus::Loaded) => {}
        Some(EntryStatus::Playing) => return Err(CoreError::invalid("Cette ligne est à l'antenne : elle ne se modifie plus.")),
        Some(_) => {
            return Err(CoreError::invalid(
                "Cette ligne est déjà passée à l'antenne : elle ne se modifie plus.",
            ));
        }
    }
    if target.kind == ItemKind::Voicetrack || target.read_overlay().is_some() {
        return Err(CoreError::invalid(
            "Heure déjà chargée : les voix de son LOG ne se modifient plus. Retouchez-les dans la playlist d'antenne.",
        ));
    }
    if let (Some(line), Some(playlist)) = (on_playlist, &loaded.playlist) {
        let rows: Vec<LogEntryRow> = stored.lines.iter().map(|r| (**r).clone()).collect();
        if frozen_ids(playlist, hour.hour_start_utc, &rows, loaded.now_utc).contains(&line) {
            return Err(CoreError::invalid(LoadedHourEdit::FROZEN));
        }
    }
    Ok(())
}

/// L'heure prise par une edition.
struct Claimed {
    stored: StoredHour,
    /// L'heure principale prise avec une heure d'ecran.
    main_id: Option<i64>,
    /// Edition d'une heure deja chargee.
    loaded: bool,
    /// Geste fait depuis l'heure principale ([`EditRequest::from_main_hour`]).
    from_main_hour: bool,
}

/// Prend l'heure dans la transaction ouverte, la relit et la marque « modifiée à la main ».
async fn claim(
    db: &mut RadioDbContext,
    station_id: i32,
    head: &LogHourRow,
    request: &EditRequest<'_>,
    now_utc: DateTime,
) -> Result<Claimed> {
    // Heure d'ecran integree (etat 2) ou retrait depuis l'heure : l'heure principale qui porte ses copies est prise d'abord (ordre fixe principale puis ecran, celui
    // du chargeur).
    let mut main_id = None;
    let of_hour = || params![head.id];
    if head.log_list_id != MAIN {
        let main = "`StationId` = ? AND `LogListId` = 0 AND `HourStartUtc` = ?";
        let main = db
            .query::<LogHourRow>()
            .filter(main, params![station_id, head.hour_start_utc])
            .column::<i64>("`Id`")
            .await?;
        let state = db
            .query::<LogHourRow>()
            .filter("`Id` = ?", of_hour())
            .column::<i32>("`State`")
            .await?;
        main_id = main.filter(|_| request.from_main_hour || state == Some(screen_integration::INTEGRATED_STATE));
        if let Some(id) = main_id {
            claim_or_refuse(db, id, "L'heure principale qui intègre cet écran", HourClaim::Planned(None)).await?;
        }
    }
    // Version et etat de l'heure AVANT la prise, lus dans la transaction et exiges par la prise (rien ne s'intercale entre les deux). Heure chargee : prise par
    // `HourClaim::Loaded`, seulement par les routes du log ; toute autre ecriture prend la forme `Planned` et refuse une heure chargee.
    let before = db
        .query::<LogHourRow>()
        .filter("`Id` = ?", of_hour())
        .column::<(i32, i32, bool)>("`Version`, `State`, `IsFree`")
        .await?;
    let (version, state, is_free) = before.ok_or_else(|| CoreError::argument("L'heure n'existe plus : relisez le LOG."))?;
    let claim = if request.loaded.is_some() && state == 1 {
        HourClaim::Loaded(version)
    } else {
        HourClaim::Planned(Some(version))
    };
    if matches!(claim, HourClaim::Loaded(_)) && is_free {
        return Err(CoreError::invalid(LOADED_FREE_HOUR));
    }
    if request.expected_version.is_some_and(|asked| asked != version) {
        return Err(CoreError::invalid(format!(
            "L'heure a été modifiée entre-temps (version {version}) : relisez-la, puis recommencez."
        )));
    }
    claim_or_refuse(db, head.id, "L'heure", claim).await?;

    let stored = StoredHour::first(db.query::<LogHourRow>().filter("`Id` = ?", of_hour())).await?;
    let mut stored = stored.ok_or_else(|| CoreError::argument("L'heure n'existe plus : relisez le LOG."))?;
    // Heure chargee : jugee sur la ligne relue apres la prise (ligne visee figee, passee, voix, heure libre qui precede, etc.) ; un refus annule la prise.
    let target = match request.target {
        EditTarget::Entry(id) => stored.lines.iter().find(|e| e.id == id).map(|e| &**e),
        EditTarget::Hour { .. } => None,
    };
    check_loaded_edit(db, &stored, request.loaded, target).await?;
    let hour = &mut stored.hour;
    let loaded = hour.state == 1;
    // Version jouee : celle d'avant cette edition (jamais la version apres la prise : l'edition paraitrait deja a l'antenne).
    if loaded {
        hour.loaded_version.get_or_insert(version);
    }
    // Audit (ADR-0031) ; version deja augmentee par la prise.
    hour.is_manually_edited = true;
    hour.edited_by = Some(request.author.name().to_owned());
    hour.edited_from = request.author.from.map(str::to_owned);
    hour.edited_at_utc = Some(now_utc);
    Ok(Claimed {
        stored,
        main_id,
        loaded,
        from_main_hour: request.from_main_hour,
    })
}

/// Un conflit qu'une edition ne recalcule pas : garde (sans sa position, qui a pu changer). Durees et reperes, lignes hors masque et note d'edition sont reecrits.
fn survives_edit(c: &ScheduleConflictDto, hour_is_empty: bool) -> bool {
    let detail = c.detail.as_deref().unwrap_or_default();
    match c.kind {
        kind if is_timing_conflict(kind) => false,
        // Notes gardees : spots retires depuis l'heure ; retrait de l'ecran, tant que l'heure de l'ecran reste vide.
        ScheduleConflictKind::ManualEdit => {
            detail.starts_with(SCREEN_LINE_NOTE_DETAIL) || (hour_is_empty && detail.starts_with(SCREEN_REMOVED_NOTE_DETAIL))
        }
        ScheduleConflictKind::ItemUnavailable => c.severity != ConflictSeverity::Warning,
        // Notes d'edition ecrites avant `ManualEdit`.
        ScheduleConflictKind::RuleRelaxed => {
            let note = c.message.starts_with("Heure modifiée à la main") || c.message.starts_with("Voice track inséré à la main");
            !(note && c.severity == ConflictSeverity::Info)
        }
        _ => true,
    }
}

/// Recalcule l'heure modifiee (durees, conflits, note d'edition), l'ecrit et met a jour ce qui en depend.
async fn write_edit(
    db: &mut RadioDbContext,
    station_id: i32,
    claimed: Claimed,
    ctx: &Context,
    mut entries: Vec<PlannedEntry>,
    author: Author<'_>,
    now_utc: DateTime,
) -> Result<LogHourDto> {
    let Claimed {
        mut stored,
        main_id,
        loaded,
        from_main_hour,
    } = claimed;
    let tz = ctx.time_zone();
    let h = stored.hour.hour_start_utc;
    let is_main = stored.hour.log_list_id == MAIN;
    // Heure libre : aucune heure fixe ou souple interne, quelle que soit l'edition (import, deplacement compris) ; elle part a son top.
    if stored.hour.is_free {
        strip_free_hour_times(&mut entries);
    }
    let mut conflicts = mapping::conflicts_from_json(&stored.hour.conflicts_json);
    conflicts.retain(|c| survives_edit(c, entries.is_empty()));
    conflicts.iter_mut().for_each(|c| c.position = None);
    // Liste principale : les ecrans de l'heure restent reserves (heure complete, ecrans compris).
    let (mut screens, mut integrated) = (ScreenPlan::default(), Vec::new());
    if is_main {
        screens = load_screens(db, station_id, tz, &[h]).await?;
        integrated = integrated_lists(&entries);
    }
    let mine = screens.for_hour(h, &integrated);
    let timing = HourTiming::new(h, ctx.generation.tolerance())
        .tz(tz)
        .target_ms(ctx.target_ms)
        .screens(&mine);
    let (planned_ms, delta_ms) = timing.apply(&mut entries, &mut conflicts);
    if stored.hour.is_free {
        free_hour_duration(h, planned_ms, &mut conflicts, tz);
    }
    conflicts.extend(screens.conflicts(h, tz, &integrated));
    // Masque de diffusion / periode : une ligne placee a la main hors de son masque est signalee, jamais refusee.
    for (e, i) in entries.iter().zip(0..) {
        let Some(c) = &e.candidate else { continue };
        let local = e.scheduled_at_utc.in_zone(tz);
        if c.is_available_at(local) {
            continue;
        }
        let (kind, severity) = (ScheduleConflictKind::ItemUnavailable, ConflictSeverity::Warning);
        conflicts.push(ScheduleConflictDto {
            kind,
            severity,
            hour_start_utc: h,
            position: Some(i),
            message: format!(
                "{} est hors masque de diffusion ou hors dates de validité {} : placé à la main, il passera quand même.",
                c.name(),
                day_at(local)
            ),
            advice: Some(schedule_conflict_text::default_advice(kind, Some(severity))),
            detail: Some(format!(
                "élément n° {} · {} (heure locale) · position {}",
                c.id,
                invariant_day_hms(local),
                i + 1
            )),
        });
    }
    let (version, by) = (stored.hour.version, author.name());
    let from = |open: &str, close: &str| author.from.map(|f| format!("{open}{f}{close}")).unwrap_or_default();
    let local = now_utc.in_zone(tz);
    conflicts.push(manual_note(
        h,
        format!(
            "Heure modifiée à la main le {} à {} par {by}{} · v{version}",
            dm(local),
            hm(local),
            from(" (", ")")
        ),
        format!("v{version} · {by}{} · {}", from(" @ ", ""), universal(now_utc)),
    ));
    if loaded {
        // Heure chargee : la playlist ne suit pas avant « Recharger l'heure » ; les lignes de playlist dont la ligne de log disparait (retiree, remplacee, ou ligne
        // non chargee au lien en attente) sortiront au rechargement, elles seules.
        let played = stored.hour.loaded_version.unwrap_or_default();
        conflicts.push(manual_note(
            h,
            loaded_hour_reload::EDITED_WHILE_LOADED.to_owned(),
            format!("v{version} · jouée : v{played}"),
        ));
        let kept: HashSet<i64> = entries.iter().filter_map(|e| e.row_id).collect();
        let gone = stored.lines.iter().filter(|r| !kept.contains(&r.id) && matches!(r.state, 0 | 1));
        let dropped: Vec<i64> = gone.filter_map(|r| r.playlist_entry_id).collect();
        if !dropped.is_empty() {
            let known = dropped_ids::list(stored.hour.dropped_entry_ids.as_deref());
            stored.hour.dropped_entry_ids = dropped_ids::write(known.into_iter().chain(dropped));
        }
    }
    let hour = &mut stored.hour;
    hour.planned_ms = planned_ms;
    hour.delta_ms = delta_ms;
    hour.screens_ms = screen_timeline::total(&mine);
    hour.conflicts_json = mapping::conflicts_to_json(&conflicts);

    stored.rewrite(&entries, station_id);
    let mut save = db.save();
    stored.stage(&mut save);
    save.commit().await?;
    // Heure principale : les ecrans dont les lignes y sont (ou n'y sont plus, apres un import) changent d'etat ; ecran retouche : la copie de l'heure principale suit
    // et sa duree est recalculee avec la nouvelle duree de l'ecran, dans la meme transaction.
    if is_main {
        apply_integration(db, station_id, h, &integrated, None).await?;
    } else {
        retime_main_hours(db, station_id, h, h.add_ms(HOUR_MS.into()), &HashSet::new(), now_utc).await?;
        // Geste fait depuis l'heure (retirer un spot, retirer l'ecran) : l'heure principale passe « modifiée à la main » elle aussi, avec l'auteur (audit ADR-0031).
        // Pas pour une retouche dans la liste de l'ecran (trafic, suppression d'un media) : l'heure principale reste regenerable et rechargeable ; ses copies suivent
        // l'ecran sans la figer.
        if let Some(id) = main_id.filter(|_| from_main_hour) {
            db.query::<LogHourRow>()
                .filter("`Id` = ?", params![id])
                .update(
                    "`IsManuallyEdited` = ?, `EditedBy` = ?, `EditedFrom` = ?, `EditedAtUtc` = ?",
                    params![true, by, author.from, now_utc],
                )
                .await?;
        }
    }
    Ok(mapping::log_hour_dto(&stored.into_row()))
}

impl SchedulingService {
    /// Edition d'une heure planifiee, d'un seul tenant (complement ADR-0026 du 2026-11-17) : dans une transaction, l'heure est prise par [`claim_hour`] (jamais une
    /// heure chargee), modifiee, recalculee ; pour une heure d'ecran, l'heure principale qui l'integre est prise avant elle et ses copies suivent dans le meme commit :
    /// le chargeur ne voit jamais un ecran retouche avec des copies perimees.
    pub(super) async fn edit<M: Mutation>(
        &self,
        station_id: i32,
        request: EditRequest<'_>,
        mutation: &mut M,
    ) -> Result<LogHourDto, M::Error> {
        let mut db = self.db.context();
        let head = edited_hour(&mut db, station_id, &request).await.map_err(SchedulingError::from)?;
        // Contexte de tirage (catalogue, regles, horloges, historique des AUTRES heures : celle-ci est exclue) : lectures seules, independantes de l'etat pris, faites
        // hors de la transaction pour ne pas tenir le verrou d'ecriture SQLite pendant le chargement du catalogue. Un historique un peu ancien etait deja la regle
        // avant la prise.
        let hours = [head.hour_start_utc];
        let scope = Scope {
            station_id,
            from_utc: head.hour_start_utc,
            to_utc: head.hour_start_utc.add_ms(HOUR_MS.into()),
            replaced_hours: &hours,
            log_list_id: head.log_list_id,
            replaced_playlist_ids: &[],
        };
        let mut preloaded = Some(Context::load(&mut db, scope).await.map_err(SchedulingError::from)?);
        if let Some(hook) = &self.before_write {
            hook().await;
        }
        let db = &mut db;
        transaction!(db, {
            let now_utc = (self.now)();
            let mut claimed = claim(db, station_id, &head, &request, now_utc)
                .await
                .map_err(SchedulingError::from)?;
            // Contexte lu avant la transaction (premier essai) ; une relance (MariaDB) le relit : la mutation l'a modifie (historique).
            let mut ctx = match preloaded.take() {
                Some(ctx) => ctx,
                None => Context::load(db, scope).await.map_err(SchedulingError::from)?,
            };
            let mut entries = claimed.stored.planned(Some(&ctx.generation.catalog));
            for e in &entries {
                if let Some(c) = &e.candidate {
                    ctx.generation.history.record(c, e.scheduled_at_utc);
                }
            }
            let mut index = 0;
            if let EditTarget::Entry(id) = request.target {
                index = aimed_line(&entries, id).map_err(SchedulingError::from)?;
            }
            let mut edit = Edit {
                db: &mut *db,
                ctx: &mut ctx,
                hour: &mut claimed.stored.hour,
                rows: &claimed.stored.lines,
                list: &mut entries,
                index,
                now_utc,
            };
            mutation.apply(&mut edit).await?;
            let hour = write_edit(db, station_id, claimed, &ctx, entries, request.author, now_utc)
                .await
                .map_err(SchedulingError::from)?;
            Ok::<_, M::Error>(hour)
        })
    }

    /// Remplace une ligne : par un element precis, ou par un nouveau tirage dans la source du creneau (regles respectees vis-a-vis du reste du log).
    pub async fn replace_entry(
        &self,
        station_id: i32,
        entry_id: i64,
        media_item_id: Option<i64>,
        seed: Option<i32>,
        author: Author<'_>,
        loaded: Option<&LoadedHourEdit>,
    ) -> Result<LogHourDto, SchedulingError> {
        let request = EditRequest {
            loaded,
            ..EditRequest::new(EditTarget::Entry(entry_id), author)
        };
        self.edit(station_id, request, &mut Replace { media_item_id, seed }).await
    }

    pub async fn remove_entry(
        &self,
        station_id: i32,
        entry_id: i64,
        author: Author<'_>,
        loaded: Option<&LoadedHourEdit>,
    ) -> Result<LogHourDto, SchedulingError> {
        let request = EditRequest {
            loaded,
            ..EditRequest::new(EditTarget::Entry(entry_id), author)
        };
        let mut remove = lines(|edit| {
            remove_line(edit.list, edit.index);
            Ok(())
        });
        self.edit(station_id, request, &mut remove).await
    }

    /// Insere un element de la mediatheque a une position de l'heure (jamais au milieu d'un ecran integre).
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_entry(
        &self,
        station_id: i32,
        hour_start_utc: DateTime,
        position: i32,
        media_item_id: i64,
        log_list_id: i32,
        author: Author<'_>,
        loaded: Option<&LoadedHourEdit>,
    ) -> Result<LogHourDto, SchedulingError> {
        let target = EditTarget::Hour {
            hour_start_utc: floor_hour(hour_start_utc),
            log_list_id,
        };
        let request = EditRequest {
            loaded,
            ..EditRequest::new(target, author)
        };
        let mut insert = lines(|edit| {
            let note = Some("ajouté à la main".to_owned());
            let e = PlannedEntry {
                note,
                ..edit.line(media_item_id)?
            };
            edit.list.insert(outside_screen(edit.list, position, false), e);
            Ok(())
        });
        self.edit(station_id, request, &mut insert).await
    }

    pub async fn move_entry(
        &self,
        station_id: i32,
        entry_id: i64,
        new_position: i32,
        author: Author<'_>,
        loaded: Option<&LoadedHourEdit>,
    ) -> Result<LogHourDto, SchedulingError> {
        let request = EditRequest {
            loaded,
            ..EditRequest::new(EditTarget::Entry(entry_id), author)
        };
        let mut shift = lines(|edit| {
            let mut e = edit.list.remove(edit.index);
            // L'heure fixe reste attachee a la position, pas a l'element deplace.
            hand_time_over(edit.list, edit.index, e.timing, e.fixed_time_utc);
            e.timing = EntryTiming::Normal;
            e.fixed_time_utc = None;
            let at = outside_screen(edit.list, new_position, i64::from(new_position) < edit.index as i64);
            edit.list.insert(at, e);
            Ok(())
        });
        self.edit(station_id, request, &mut shift).await
    }

    // ------------------------------------------------------------------ import / export d'une heure (XML Radio, M3U)

    /// Exporte une heure planifiee : « xml » (format Radio, reimportable) ou « m3u » (chemins, pour un autre logiciel).
    pub async fn export_hour(&self, station_id: i32, hour_start_utc: DateTime, format: &str, log_list_id: i32) -> Result<String> {
        let hour = self.hour(station_id, hour_start_utc, log_list_id).await?;
        let hour = hour.ok_or_else(|| no_hour(hour_start_utc))?;
        Ok(log_hour_exchange::export(&hour, format)?)
    }

    /// Remplace le contenu d'une heure planifiee par un fichier XML Radio ou M3U (l'heure est creee si elle n'existe pas). Les elements sont retrouves par identifiant
    /// puis par chemin ; un chemin inconnu devient un element « Other » joue tel quel.
    pub async fn import_hour(
        &self,
        station_id: i32,
        hour_start_utc: DateTime,
        content: &str,
        log_list_id: i32,
        author: Author<'_>,
    ) -> Result<LogHourDto, SchedulingError> {
        let h = floor_hour(hour_start_utc);
        let imported = log_hour_exchange::import(content).map_err(CoreError::from)?;
        let mut db = self.db.context();
        let one = "`StationId` = ? AND `LogListId` = ? AND `HourStartUtc` = ?";
        if !db
            .query::<LogHourRow>()
            .filter(one, params![station_id, log_list_id, h])
            .any()
            .await?
        {
            let mut row = LogHourRow {
                station_id,
                log_list_id,
                hour_start_utc: h,
                clock_name: Some("import".into()),
                generated_at_utc: (self.now)(),
                ..LogHourRow::default()
            };
            db.add(&mut row).await?;
        }
        // Element de chaque ligne importee, par son chemin.
        let mut by_path = Vec::with_capacity(imported.len());
        for item in &imported {
            let mut id = None;
            if !item.file_path.is_empty() {
                let file = "`StationId` = ? AND `FilePathHash` = ?";
                id = db
                    .query::<MediaItem>()
                    .filter(file, params![station_id, hash_path(&item.file_path)])
                    .column::<i64>("`Id`")
                    .await?;
            }
            by_path.push(id);
        }
        let target = EditTarget::Hour {
            hour_start_utc: h,
            log_list_id,
        };
        let mut import = lines(|edit| {
            let catalog = &edit.ctx.generation.catalog;
            let entry = |(item, id): (&log_hour_exchange::ImportedEntry, &Option<i64>)| {
                let known = item
                    .media_item_id
                    .and_then(|id| catalog.by_id(id))
                    .or_else(|| catalog.by_id((*id)?));
                let e = match known {
                    Some(c) => PlannedEntry {
                        note: Some("importé".into()),
                        ..PlannedEntry::from_candidate(c)
                    },
                    None => {
                        let duration_ms = item.duration_ms.max(0);
                        let cues = CuePointsDto {
                            cue_out_ms: Some(duration_ms).filter(|d| *d > 0),
                            ..CuePointsDto::default()
                        };
                        PlannedEntry {
                            kind: item.kind,
                            title: item.title.clone(),
                            artist: item.artist.clone(),
                            file_path: item.file_path.clone(),
                            duration_ms,
                            air_length_ms: radio_automation::air_time::line_ms(item.kind, Some(&item.file_path), &cues, duration_ms),
                            cues,
                            note: Some("importé (hors médiathèque)".into()),
                            ..PlannedEntry::default()
                        }
                    }
                };
                PlannedEntry {
                    timing: item.timing,
                    fixed_time_utc: (item.timing != EntryTiming::Normal).then(|| h.add_ms(item.offset_ms.into())),
                    source_label: Some(item.source_label.clone().unwrap_or_else(|| "import".into())),
                    ..e
                }
            };
            *edit.list = imported.iter().zip(&by_path).map(entry).collect();
            Ok(())
        });
        self.edit(station_id, EditRequest::new(target, author), &mut import).await
    }

    // ------------------------------------------------------------------ programmation par defaut (demo, tests, premiere mise en service)

    /// Cree une horloge standard « musique + habillage » (heure fixe a :00, jingle, remplissage jusqu'a :20, repere souple, jingle, remplissage jusqu'a :40, jingle,
    /// remplissage jusqu'a la fin) et l'affecte a toute la grille. Le jingle est le premier element de type Jingle de la station, s'il existe.
    pub async fn create_default_programming(&self, station_id: i32, code: &str) -> Result<ClockDto> {
        let mut db = self.db.context();
        let jingle = db
            .query::<MediaItem>()
            .filter(
                "`StationId` = ? AND `Kind` = ? AND NOT `IsMissing` AND `IsEnabled`",
                params![station_id, ItemKind::Jingle.value()],
            )
            .order_by("`Id`")
            .column::<i64>("`Id`")
            .await?;
        let category_id = db
            .query::<Category>()
            .filter(
                "`StationId` = ? AND `Kind` = ? AND `ParentId` IS NULL",
                params![station_id, ItemKind::Music.value()],
            )
            .order_by("`SortOrder`, `Id`")
            .column::<i32>("`Id`")
            .await?;
        let mut slots: Vec<ClockSlotDto> = Vec::new();
        let mut add = |slot: ClockSlotDto| {
            let position = slots.len() as i32;
            slots.push(ClockSlotDto { position, ..slot });
        };
        for (minute, timing) in [(0, 1), (20, 2), (40, 2)] {
            add(ClockSlotDto {
                kind: ClockSlotKind::Marker,
                offset_ms: minute * 60_000,
                timing,
                ..ClockSlotDto::default()
            });
            if jingle.is_some() {
                add(ClockSlotDto {
                    kind: ClockSlotKind::Item,
                    label: Some("Jingle".into()),
                    media_item_id: jingle,
                    ..ClockSlotDto::default()
                });
            }
            add(ClockSlotDto {
                kind: ClockSlotKind::Fill,
                label: Some("Musique".into()),
                source: PickSourceDto {
                    category_id,
                    ..PickSourceDto::default()
                },
                ..ClockSlotDto::default()
            });
        }
        let clock = ClockDto {
            station_id,
            code: code.to_owned(),
            name: "Standard musique + habillage".into(),
            color: Some("#4A90E2".into()),
            notes: Some("Horloge par défaut créée automatiquement".into()),
            slots,
            ..ClockDto::default()
        };
        let clock = self.save_clock(&clock, None).await?;
        let cells = (0..7).flat_map(|day_of_week| {
            (0..24).map(move |hour| GridAssignmentDto {
                day_of_week,
                hour,
                clock_id: clock.id,
                ..GridAssignmentDto::default()
            })
        });
        self.set_grid(station_id, &cells.collect::<Vec<_>>()).await?;
        Ok(clock)
    }
}

fn no_hour(hour_start_utc: DateTime) -> CoreError {
    CoreError::argument(format!("Aucune heure de log à {}", universal(hour_start_utc)))
}

/// Rang de la ligne visee. Ecran integre (creneau Ecran) : ses lignes sont une copie de la liste de l'ecran, elles se modifient la-bas (la copie suit).
fn aimed_line(entries: &[PlannedEntry], id: i64) -> Result<usize> {
    let index = entries.iter().position(|e| e.row_id == Some(id));
    let index = index.ok_or_else(|| CoreError::argument(format!("Ligne de log #{id} inconnue")))?;
    if entries[index].screen_list_id.is_some() {
        return Err(CoreError::invalid(format!(
            "Cette ligne fait partie de l'écran « {} » intégré à l'heure : modifiez-la dans la liste de l'écran (sélecteur LISTE), l'heure principale suivra.",
            entries[index].screen_name.as_deref().unwrap_or("écran")
        )));
    }
    Ok(index)
}

/// L'heure visee par une edition, telle que lue avant la transaction ; refusee tout de suite si elle est chargee.
async fn edited_hour(db: &mut RadioDbContext, station_id: i32, request: &EditRequest<'_>) -> Result<LogHourRow> {
    let hours = match request.target {
        EditTarget::Entry(id) => {
            let entry = db
                .query::<LogEntryRow>()
                .filter("`Id` = ? AND `StationId` = ?", params![id, station_id]);
            let hour = entry.column::<i64>("`LogHourId`").await?;
            let hour = hour.ok_or_else(|| CoreError::argument(format!("Ligne de log #{id} inconnue")))?;
            db.query::<LogHourRow>().filter("`Id` = ?", params![hour])
        }
        EditTarget::Hour {
            hour_start_utc,
            log_list_id,
        } => {
            let one = "`StationId` = ? AND `LogListId` = ? AND `HourStartUtc` = ?";
            db.query::<LogHourRow>()
                .filter(one, params![station_id, log_list_id, hour_start_utc])
        }
    };
    let head = hours.first().await?.ok_or_else(|| match request.target {
        EditTarget::Entry(id) => CoreError::argument(format!("Ligne de log #{id} inconnue")),
        EditTarget::Hour { hour_start_utc, .. } => no_hour(hour_start_utc),
    })?;
    // Heure chargee : seulement par les routes du log (`loaded`), sur la liste principale ; jugee de nouveau dans la transaction.
    if head.state == 1 && (request.loaded.is_none() || head.log_list_id != MAIN) {
        return Err(already_loaded(head.hour_start_utc));
    }
    Ok(head)
}

/// Tolerance de duree d'une heure.
pub(crate) fn tolerance(seconds: i32) -> TimeSpan {
    TimeSpan::from_secs(seconds.max(0).into())
}
