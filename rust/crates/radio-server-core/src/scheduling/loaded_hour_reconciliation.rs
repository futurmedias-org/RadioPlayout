//! Porte de `LoadedHourReconciliation.cs` : « Recharger l'heure », sans base ni playlist vivante.

use std::collections::{HashMap, HashSet};

use chrono::TimeDelta;
use indexmap::IndexMap;
use radio_automation::{DateTimeSpans, EntryOrigin, EntryStatus, EntryTiming, PlaylistEntry, PlaylistRow};
use radio_contracts::{DateTime, ItemKind, loaded_hour_regeneration, loaded_hour_reload as rules, media_delete_rules};
use radio_server_data::LogEntryRow;

use super::dotnet::hms;
use super::loaded_hour_tail::{
    Fingerprint, HARD_GUARD, announced_lines, announced_titles, fingerprint, handover_utc, hard_soon, index_by_id, longest_increasing,
    playing_id, project_starts, short_hash, snapshot,
};

/// Ecart de depart au-dela duquel un avertissement est donne.
const TOLERANCE: TimeDelta = TimeDelta::seconds(1);

/// Heure imposee d'une ligne : son calage et son heure.
type Timing = (EntryTiming, Option<DateTime>);

/// Une place de la nouvelle suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlotSource {
    /// Une ligne de playlist gardee (identifiant).
    Reuse(i64),
    /// Une ligne de log qui entre (identifiant de la ligne de log).
    New(i64),
}

impl SlotSource {
    /// Identifiant dans [`LoadedHourReconciliation::starts`] : celui de la ligne gardee, ou celui de la ligne de log, negatif.
    pub fn key(self) -> i64 {
        match self {
            SlotSource::Reuse(id) => id,
            SlotSource::New(row) => -row,
        }
    }
}

/// Une place de la nouvelle suite, avec son heure imposee.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub source: SlotSource,
    pub timing: EntryTiming,
    pub fixed_time_utc: Option<DateTime>,
}

/// « Recharger l'heure » (contrat 1.35, complement ADR-0011 du 2026-11-17) : le rapprochement de la playlist d'antenne d'une heure chargee avec son log modifie
/// depuis le chargement. Frere de [`super::loaded_hour_tail::LoadedHourTail`]. Un rapprochement, pas un remplacement :
///
/// - **Ancre** : la derniere ligne intouchable de la playlist jusqu'a la derniere ligne de l'heure (ce qui joue, ce qui est passe, une ligne prechargee, un depart
///   a moins de [`loaded_hour_regeneration::IMMINENT_GUARD`], une heure fixe a moins de [`HARD_GUARD`], des « extraits à venir » montes et les titres qu'ils
///   annoncent, tout un ecran integre dont une ligne est intouchable). Avant elle et elle comprise, rien ne bouge.
/// - **Apres l'ancre**, de la premiere a la derniere ligne a venir de l'heure : l'ordre du log. Une ligne de playlist liee a sa ligne de log est **reutilisee**
///   (meme identifiant, memes retouches, meme lien de facturation des ecrans) ; une ligne de log ajoutee (etat 0) entre ; une ligne dont la ligne de log a ete
///   retiree ou remplacee (`LogHourRow::dropped_entry_ids`) sort ; une ligne de log trop tardive (placee avant ce qui ne bouge plus) ne passe pas (etat 3,
///   [`rules::TOO_LATE_NOTE`]). Une ligne de log liee a une ligne retiree a la main ne revient jamais.
/// - Les lignes etrangeres au log de l'heure (ajout a la main, bouche-trou, ecran insere par son evenement, voix posee) restent ; une ligne de l'heure venue du log
///   que le log ne connait pas reste, sauf empreinte d'une ligne non chargee retiree ([`dropped_ids`]), ancrees apres la ligne qui les precedait (sans
///   `keep_manual`, les ajouts a la main et bouche-trous sortent).
/// - Heures imposees : celles du log, mais jamais une heure qui n'est plus dans la playlist de l'heure (retiree au chargement : heure calee, chargee en entier,
///   apres une heure libre) ni une heure deja passee ou a moins de [`HARD_GUARD`] ; une ligne reutilisee dont l'heure est celle du log ne change pas.
/// - Coupure entre la playlist et le log : une ligne de l'heure venue du log sans ligne de log est **adoptee** par une ligne de log non chargee de meme contenu
///   (aucun doublon au rechargement suivant).
///
/// Recharger deux fois de suite ne change rien la seconde fois.
#[derive(Debug, Clone, Default)]
pub struct LoadedHourReconciliation {
    pub hour_start_utc: DateTime,
    /// Pourquoi rien ne peut se faire ; `None` sinon.
    pub refusal: Option<String>,
    /// Ligne apres laquelle la suite rapprochee commence (`None` : en tete de playlist).
    pub after_id: Option<i64>,
    /// Lignes de la suite a la lecture, dans l'ordre (toutes a venir, d'un seul tenant apres `after_id`).
    pub region_ids: Vec<i64>,
    /// Lignes en attente devant la suite a la lecture : rien ne doit s'y glisser ni en partir avant le rapprochement.
    pub before_ids: Vec<i64>,
    pub playing_id: Option<i64>,
    /// Empreinte de chaque ligne de la suite a la lecture : retouchee depuis, rien ne se fait.
    pub fingerprints: HashMap<i64, Fingerprint>,
    /// La nouvelle suite, dans l'ordre.
    pub new_region: Vec<Slot>,

    pub added: Vec<LogEntryRow>,
    pub removed: Vec<PlaylistEntry>,
    pub moved: Vec<PlaylistEntry>,
    /// Lignes reutilisees dont l'heure imposee change (avec la nouvelle).
    pub retimed: Vec<(PlaylistEntry, EntryTiming, Option<DateTime>)>,
    pub kept: Vec<(PlaylistEntry, &'static str)>,
    pub too_late: Vec<LogEntryRow>,
    /// Lignes ajoutees au log dont l'element n'est plus dans la mediatheque (supprime, fichier manquant) : elles n'entrent pas (etat 3, note).
    pub missing: Vec<LogEntryRow>,
    /// Lignes retirees du log qui ne bougent plus (prechargees, a l'antenne, imminentes) : elles passent quand meme.
    pub frozen_dropped: Vec<PlaylistEntry>,
    /// Lignes de log non chargees qui adoptent une ligne de playlist de meme contenu (coupure entre la playlist et le log).
    pub adopted: Vec<(LogEntryRow, i64)>,
    /// Lignes de l'heure qui ne bougent pas : passees, a l'antenne, prechargees, sur le point de partir.
    pub frozen: usize,
    /// Depart prevu de la premiere place de la nouvelle suite.
    pub from_utc: Option<DateTime>,
    /// Depart prevu de chaque ligne de la nouvelle suite ([`SlotSource::key`]).
    pub starts: HashMap<i64, DateTime>,
    pub warnings: Vec<String>,
    /// Empreinte de la decision (version du log, lignes qui entrent, sortent, bougent, changent d'heure, trop tardives, adoptees) : l'apercu la donne, la
    /// confirmation la rend.
    pub token: String,
}

/// Ce que [`LoadedHourReconciliation::plan`] lit en plus de la playlist et des lignes de log.
pub struct PlanRequest<'a> {
    pub now_utc: DateTime,
    /// Lignes de playlist dont la ligne de log a disparu.
    pub dropped: &'a HashSet<i64>,
    /// La ligne de playlist que le chargement ferait d'une ligne de log (heures imposees comprises, identifiant 0).
    pub wanted: &'a dyn Fn(&LogEntryRow) -> PlaylistEntry,
    /// Version du log.
    pub version: i32,
    pub keep_manual: bool,
    /// Heure ecrite dans les avertissements (heure locale de la station).
    pub local: &'a dyn Fn(DateTime) -> String,
    /// Lignes de log dont l'element n'est plus dans la mediatheque.
    pub unavailable: &'a HashSet<i64>,
}

impl<'a> PlanRequest<'a> {
    /// Les ajouts a la main gardes, rien d'indisponible, les heures ecrites en UTC.
    pub fn new(now_utc: DateTime, dropped: &'a HashSet<i64>, wanted: &'a dyn Fn(&LogEntryRow) -> PlaylistEntry, version: i32) -> Self {
        static NONE: std::sync::LazyLock<HashSet<i64>> = std::sync::LazyLock::new(HashSet::new);
        PlanRequest {
            now_utc,
            dropped,
            wanted,
            version,
            keep_manual: true,
            local: &|t| format!("{} UTC", hms(t)),
            unavailable: &NONE,
        }
    }
}

/// Une ligne de log et une ligne de playlist portent le meme element (meme fiche, meme fichier, meme nature).
fn same_item(r: &LogEntryRow, e: &PlaylistEntry) -> bool {
    r.media_item_id == e.media_item_id && r.file_path == e.file_path && r.kind == e.kind
}

/// Derniere ligne de l'heure dans la playlist.
fn last_of_hour(playlist: &[PlaylistEntry], hour: DateTime) -> Option<usize> {
    playlist.iter().rposition(|e| e.log_hour_utc == Some(hour))
}

/// L'ancre de l'heure `hour` dans la playlist : le nombre de lignes, depuis la tete, qui ne bougent plus (0 : aucune), soit jusqu'a la derniere ligne intouchable
/// avant la fin de l'heure. Intouchable : a l'antenne ou passee, prechargee, depart a moins de [`loaded_hour_regeneration::IMMINENT_GUARD`], heure fixe a moins de
/// [`HARD_GUARD`], « extraits à venir » montes et titres qu'ils annoncent, tout un ecran integre dont une ligne l'est. Tout ce qui est a l'ancre ou avant ne bouge
/// pas : ni au rechargement, ni par l'edition du log ([`frozen_ids`]).
pub fn anchor(playlist: &[PlaylistEntry], hour: DateTime, rows: &[LogEntryRow], now_utc: DateTime) -> usize {
    let Some(last_mine) = last_of_hour(playlist, hour) else { return 0 };
    let index = index_by_id(playlist);
    let starts = project_starts(playlist, now_utc);
    let imminent = now_utc + loaded_hour_regeneration::IMMINENT_GUARD;
    let mut frozen: Vec<bool> = playlist[..=last_mine]
        .iter()
        .map(|e| {
            e.status != EntryStatus::Queued
                || announced_titles(e) > 0
                || starts.get(&e.id).is_some_and(|at| *at < imminent)
                || hard_soon(e, now_utc)
        })
        .collect();
    // Titres annonces par des « extraits à venir » montes : ils passent tels quels.
    for j in announced_lines(playlist, last_mine + 1) {
        if j <= last_mine {
            frozen[j] = true;
        }
    }
    // Ecran integre dont une ligne ne bouge plus : il reste entier.
    let mut screens: IndexMap<i32, Vec<usize>> = IndexMap::new();
    for r in rows {
        if let (Some(list), Some(k)) = (r.screen_list_id, r.playlist_entry_id.and_then(|id| index.get(&id))) {
            screens.entry(list).or_default().push(*k);
        }
    }
    loop {
        let anchor = frozen.iter().rposition(|f| *f).map_or(0, |k| k + 1);
        let mut grew = false;
        for lines in screens.values() {
            let loose = |k: usize| k <= last_mine && !frozen[k];
            if !lines.iter().any(|k| *k < anchor) || !lines.iter().any(|k| *k >= anchor && loose(*k)) {
                continue;
            }
            let caught: Vec<usize> = lines.iter().copied().filter(|k| loose(*k)).collect();
            for k in caught {
                frozen[k] = true;
                grew = true;
            }
        }
        if !grew {
            return anchor;
        }
    }
}

/// Lignes de la playlist qui ne bougent plus pour l'heure `hour` : l'ancre et tout ce qui la precede ([`anchor`]).
pub fn frozen_ids(playlist: &[PlaylistEntry], hour: DateTime, rows: &[LogEntryRow], now_utc: DateTime) -> HashSet<i64> {
    playlist[..anchor(playlist, hour, rows, now_utc)].iter().map(|e| e.id).collect()
}

/// Les lignes etrangeres au log de l'heure, chacune avec la ligne qui la precedait dans la suite (`None` : en tete).
struct Foreign<'a> {
    lines: Vec<(&'a PlaylistEntry, &'static str)>,
    anchors: HashMap<i64, Option<i64>>,
}

impl Foreign<'_> {
    /// Pose les lignes etrangeres qui suivaient `id`, puis celles qui les suivaient.
    fn place_after(&self, id: Option<i64>, slots: &mut Vec<Slot>) {
        for (e, _) in &self.lines {
            if self.anchors[&e.id] == id {
                slots.push(Slot {
                    source: SlotSource::Reuse(e.id),
                    timing: e.timing,
                    fixed_time_utc: e.fixed_time_utc,
                });
                self.place_after(Some(e.id), slots);
            }
        }
    }
}

impl LoadedHourReconciliation {
    pub fn changes_playlist(&self) -> bool {
        !(self.added.is_empty() && self.removed.is_empty() && self.moved.is_empty() && self.retimed.is_empty())
    }

    pub fn changes_log(&self) -> bool {
        !(self.added.is_empty() && self.too_late.is_empty() && self.missing.is_empty() && self.adopted.is_empty())
    }

    fn refuse(hour: DateTime, why: String) -> Self {
        LoadedHourReconciliation {
            hour_start_utc: hour,
            refusal: Some(why),
            ..Default::default()
        }
    }

    /// Lit la playlist (copie, dans l'ordre) pour l'heure `hour` et ses lignes de log `rows`.
    pub fn plan(playlist: &[PlaylistEntry], hour: DateTime, rows: &[LogEntryRow], request: &PlanRequest<'_>) -> Self {
        let PlanRequest {
            now_utc,
            dropped,
            wanted,
            version,
            keep_manual,
            local,
            unavailable,
        } = *request;
        let mine = |e: &PlaylistEntry| e.log_hour_utc == Some(hour);
        let from_log = |e: &PlaylistEntry| mine(e) && e.origin == EntryOrigin::Log;
        let Some(last_mine) = last_of_hour(playlist, hour) else {
            return Self::refuse(
                hour,
                "plus aucune ligne de cette heure n'est dans la playlist d'antenne : « Charger une heure » la remet".into(),
            );
        };

        // Les lignes de log sont designees par leur rang dans `ordered`.
        let mut ordered: Vec<&LogEntryRow> = rows.iter().collect();
        ordered.sort_by_key(|r| r.position);
        let mut row_of: HashMap<i64, usize> = HashMap::new();
        for (k, r) in ordered.iter().enumerate() {
            if let Some(id) = r.playlist_entry_id.filter(|_| r.state == 1) {
                row_of.entry(id).or_insert(k);
            }
        }
        let starts = project_starts(playlist, now_utc);

        // 1. L'ancre : la derniere ligne intouchable jusqu'a la derniere ligne de l'heure (meme regle que l'edition du log).
        let anchored = anchor(playlist, hour, rows, now_utc);

        // 2. La suite : de la premiere a la derniere ligne a venir de l'heure apres l'ancre (une ligne a venir avant l'ancre est intouchable par construction).
        let coming = |i: &usize| playlist[*i].is_pending() && mine(&playlist[*i]);
        let first = (anchored..=last_mine).find(coming);
        let last = (anchored..=last_mine).rfind(coming);
        let region_start = first.unwrap_or(anchored);
        let region = first.zip(last).map_or(&[][..], |(first, last)| &playlist[first..=last]);
        let ahead = &playlist[..region_start];
        let frozen = ahead.iter().filter(|e| mine(e)).count();

        // Une heure qui joue avant son heure (chargee « en suivant », sans ses heures fixes) : la recharger la ramenerait a ses reperes.
        let early = region
            .first()
            .and_then(|e| starts.get(&e.id))
            .is_some_and(|at| *at < hour - TOLERANCE);
        if frozen == 0 && early {
            return Self::refuse(
                hour,
                "cette heure passe avant son heure (chargée « en suivant », sans ses heures fixes) : la recharger la ramènerait à ses heures fixes et \
                 l'antenne attendrait. Laissez-la jouer telle quelle, ou retirez ses lignes à venir et rechargez-la à son heure (« Charger une heure »)"
                    .into(),
            );
        }

        // Position de log la plus haute de ce qui ne bouge plus : une ligne ajoutee au log avant elle arrive trop tard.
        let anchor_position = ahead
            .iter()
            .filter(|e| mine(e))
            .filter_map(|e| row_of.get(&e.id))
            .map(|k| ordered[*k].position)
            .max()
            .unwrap_or(-1);
        // Defense : une ligne retiree du log qui ne bouge plus (prechargee, a l'antenne, ...) passe quand meme ; une ligne ajoutee au log devant les lignes de la
        // suite la remplacait sans doute : elle arrive trop tard, sinon les deux passeraient. L'apercu le dit.
        let frozen_dropped: Vec<&PlaylistEntry> = ahead
            .iter()
            .filter(|e| e.is_pending() && mine(e) && dropped.contains(&e.id))
            .collect();

        // 3. Les lignes de la suite : liees a leur ligne de log, sorties du log, ou etrangeres (gardees, ancrees apres la ligne qui les precede).
        let mut linked: HashMap<i64, usize> = HashMap::new();
        let mut removed: Vec<&PlaylistEntry> = Vec::new();
        let mut orphans: Vec<&PlaylistEntry> = Vec::new();
        for e in region.iter().filter(|e| from_log(e)) {
            if let Some(k) = row_of.get(&e.id) {
                linked.insert(e.id, *k);
            } else if dropped.contains(&e.id) {
                removed.push(e);
            } else {
                orphans.push(e);
            }
        }
        // Coupure entre la playlist et le log. Rechargement : la ligne non chargee porte deja l'identifiant de sa ligne de playlist (lien en attente, pose avant la
        // playlist) : adoptee par cet identifiant, et par lui seul. Chargement dont les identifiants n'ont pas ete ecrits (ligne chargee sans identifiant) :
        // adoptee par son contenu.
        let mut adopted: Vec<(usize, i64)> = Vec::new();
        let mut pending_link: IndexMap<i64, usize> = IndexMap::new();
        for (k, r) in ordered.iter().enumerate() {
            if let Some(id) = r.playlist_entry_id.filter(|_| r.state == 0) {
                pending_link.entry(id).or_insert(k);
            }
        }
        let mut candidates: Vec<usize> = (0..ordered.len())
            .filter(|k| ordered[*k].state == 1 && ordered[*k].playlist_entry_id.is_none())
            .collect();
        for o in orphans {
            // Lien en attente : seulement vers une ligne de cette heure, venue du log, du meme element (un identifiant pre-attribue jamais ecrit peut avoir ete
            // redonne apres un redemarrage).
            let link = pending_link.get(&o.id).copied().filter(|k| same_item(ordered[*k], o));
            let Some(found) = link.or_else(|| candidates.iter().copied().find(|k| same_item(ordered[*k], o))) else {
                continue;
            };
            candidates.retain(|k| *k != found);
            adopted.push((found, o.id));
            linked.insert(o.id, found);
        }
        // Lien en attente dont la ligne est deja hors de la suite (prechargee, passee depuis la coupure) : adoptee aussi, sans place (jamais deux fois).
        let region_ids: HashSet<i64> = region.iter().map(|e| e.id).collect();
        for (id, k) in &pending_link {
            let outside = !region_ids.contains(id)
                && playlist
                    .iter()
                    .find(|e| e.id == *id)
                    .is_some_and(|e| from_log(e) && same_item(ordered[*k], e));
            if outside && !adopted.iter().any(|(row, _)| row == k) {
                adopted.push((*k, *id));
            }
        }
        let added_by_hand = |e: &PlaylistEntry| matches!(e.origin, EntryOrigin::Manual | EntryOrigin::Filler);
        let mut foreign = Foreign {
            lines: Vec::new(),
            anchors: HashMap::new(),
        };
        let mut removed_ids: HashSet<i64> = removed.iter().map(|e| e.id).collect();
        for e in region {
            if linked.contains_key(&e.id) || removed_ids.contains(&e.id) {
                continue;
            }
            // Ligne de l'heure venue du log, inconnue du log et non adoptee : gardee (la playlist a pu etre ecrite avant le log : « Régénérer la suite »,
            // redemarrage, recalage apres une heure libre). Seul le log la fait sortir, par son identifiant (`dropped_entry_ids` : ligne retiree du log, lien en
            // attente compris).
            if from_log(e) {
                foreign.lines.push((e, rules::KEPT_UNKNOWN));
                continue;
            }
            let reason = match e.origin {
                EntryOrigin::Manual => rules::KEPT_MANUAL,
                _ if e.screen.is_some() => loaded_hour_regeneration::KEPT_SCREEN_INSERTED,
                EntryOrigin::Filler => rules::KEPT_FILLER,
                _ => rules::KEPT_OTHER,
            };
            if !keep_manual && added_by_hand(e) && (e.log_hour_utc.is_none() || mine(e)) {
                removed.push(e);
                removed_ids.insert(e.id);
            } else {
                foreign.lines.push((e, reason));
            }
        }
        // Defense : rien ne sort que le log n'ait retire (identifiant ou empreinte) ou que l'operateur n'ait demande (sans « garder les ajouts ») ; jamais une fin
        // d'heure videe en silence.
        let unexplained: Vec<&&PlaylistEntry> = removed
            .iter()
            .filter(|e| !dropped.contains(&e.id) && (keep_manual || !added_by_hand(e)))
            .collect();
        if let Some(e) = unexplained.first() {
            return Self::refuse(
                hour,
                format!(
                    "le rechargement retirerait {} ligne(s) que le LOG n'a pas retirées (« {} »…) : rien n'a été rechargé. Retouchez la playlist d'antenne à la main",
                    unexplained.len(),
                    label(e)
                ),
            );
        }
        let first_region_position = linked
            .values()
            .map(|k| ordered[*k])
            .filter(|r| r.state == 1)
            .map(|r| r.position)
            .min()
            .unwrap_or(i32::MAX);
        let foreign_ids: HashSet<i64> = foreign.lines.iter().map(|(e, _)| e.id).collect();
        let mut survivor = None;
        for e in region.iter().filter(|e| !removed_ids.contains(&e.id)) {
            if foreign_ids.contains(&e.id) {
                foreign.anchors.insert(e.id, survivor);
            }
            survivor = Some(e.id);
        }

        // 4. Heures imposees permises : celles que les lignes de l'heure portent encore dans la suite (le chargement en a peut-etre retire).
        let still_there: Vec<Timing> = region
            .iter()
            .filter(|e| from_log(e) && e.timing != EntryTiming::Normal)
            .map(|e| (e.timing, e.fixed_time_utc))
            .collect();
        let allowed = |w: &PlaylistEntry| -> Timing {
            let at = if w.timing == EntryTiming::Hard {
                w.hard_start_utc()
            } else {
                w.fixed_time_utc
            };
            let asked = (w.timing, w.fixed_time_utc);
            let keeps = w.timing != EntryTiming::Normal && still_there.contains(&asked) && at.is_some_and(|t| t >= now_utc + HARD_GUARD);
            if keeps { asked } else { (EntryTiming::Normal, None) }
        };

        // 5. La nouvelle suite dans l'ordre du log, chaque ligne etrangere apres celle qui la precedait.
        let by_id: HashMap<i64, &PlaylistEntry> = region.iter().map(|e| (e.id, e)).collect();
        let entry_of: HashMap<usize, i64> = linked.iter().map(|(id, k)| (*k, *id)).collect();
        let adopted_rows: HashSet<usize> = adopted.iter().map(|(k, _)| *k).collect();
        let mut slots = Vec::new();
        let (mut added, mut too_late, mut missing) = (Vec::new(), Vec::new(), Vec::new());
        let mut retimed: Vec<(&PlaylistEntry, Timing)> = Vec::new();
        // Lignes de playlist qui entreront, par place : la projection les reprend.
        let mut entering: HashMap<SlotSource, PlaylistEntry> = HashMap::new();
        foreign.place_after(None, &mut slots);
        for (k, r) in ordered.iter().enumerate() {
            if let Some(id) = entry_of.get(&k) {
                let e = by_id[id];
                let w = wanted(r);
                let now = (e.timing, e.fixed_time_utc);
                let timing = if now == (w.timing, w.fixed_time_utc) { now } else { allowed(&w) };
                if timing != now {
                    retimed.push((e, timing));
                }
                slots.push(Slot {
                    source: SlotSource::Reuse(*id),
                    timing: timing.0,
                    fixed_time_utc: timing.1,
                });
                foreign.place_after(Some(*id), &mut slots);
            } else if r.state == 0 && !adopted_rows.contains(&k) && !r.is_empty_voice_slot() {
                if r.position < anchor_position || (!frozen_dropped.is_empty() && r.position < first_region_position) {
                    too_late.push((*r).clone());
                } else if unavailable.contains(&r.id) {
                    missing.push((*r).clone());
                } else {
                    let w = wanted(r);
                    let (timing, fixed_time_utc) = allowed(&w);
                    let source = SlotSource::New(r.id);
                    slots.push(Slot {
                        source,
                        timing,
                        fixed_time_utc,
                    });
                    added.push((*r).clone());
                    entering.insert(source, PlaylistEntry { id: source.key(), ..w });
                }
            }
        }

        // 6. Lignes gardees qui changent de place les unes par rapport aux autres.
        let old_rank: HashMap<i64, i32> = region
            .iter()
            .filter(|e| linked.contains_key(&e.id))
            .map(|e| e.id)
            .zip(0..)
            .collect();
        let kept_ids: Vec<i64> = slots.iter().map(|s| s.source.key()).filter(|id| linked.contains_key(id)).collect();
        let in_order = longest_increasing(&kept_ids.iter().map(|id| old_rank[id]).collect::<Vec<_>>());
        let moved: Vec<&PlaylistEntry> = kept_ids
            .iter()
            .enumerate()
            .filter(|(k, _)| !in_order.contains(k))
            .map(|(_, id)| by_id[id])
            .collect();

        // 7. Projection de la playlist une fois rapprochee : departs, voix dont une voisine change.
        let mut simulated = ahead.to_vec();
        for s in &slots {
            let line = match s.source {
                SlotSource::Reuse(id) => by_id[&id].clone(),
                SlotSource::New(_) => entering[&s.source].clone(),
            };
            simulated.push(PlaylistEntry {
                timing: s.timing,
                fixed_time_utc: s.fixed_time_utc,
                ..line
            });
        }
        simulated.extend_from_slice(&playlist[region_start + region.len()..]);
        let new_starts = project_starts(&simulated, now_utc);
        let mut warnings = voice_warnings(playlist, &simulated);
        warnings.extend(frozen_dropped.iter().map(|d| {
            format!(
                "« {} » est déjà préparé à l'antenne : il passe quand même, bien que retiré du LOG. Retirez-le dans la playlist d'antenne s'il ne doit pas passer.",
                label(d)
            )
        }));
        warnings.extend(timing_warnings(playlist, &simulated, hour, now_utc, local));

        let new_start = |s: &Slot| new_starts.get(&s.source.key()).copied();
        let token = short_hash(
            &[
                hour.ticks().to_string(),
                version.to_string(),
                if keep_manual { "True" } else { "False" }.to_owned(),
                format!("A{}", joined(added.iter().map(|r| r.id))),
                format!("R{}", joined(removed.iter().map(|e| e.id))),
                format!("M{}", joined(moved.iter().map(|e| e.id))),
                format!(
                    "T{}",
                    joined(retimed.iter().map(|(e, (timing, at))| {
                        format!(
                            "{}:{}:{}",
                            e.id,
                            timing.value(),
                            at.map(|t| t.ticks().to_string()).unwrap_or_default()
                        )
                    }))
                ),
                format!("L{}", joined(too_late.iter().map(|r| r.id))),
                format!("X{}", joined(missing.iter().map(|r| r.id))),
                format!("F{}", joined(frozen_dropped.iter().map(|e| e.id))),
                format!("D{}", joined(adopted.iter().map(|(k, id)| format!("{}:{id}", ordered[*k].id)))),
            ]
            .join("|"),
        );
        let copies = |list: Vec<&PlaylistEntry>| list.into_iter().cloned().collect::<Vec<_>>();
        LoadedHourReconciliation {
            hour_start_utc: hour,
            refusal: None,
            after_id: ahead.last().map(|e| e.id),
            region_ids: region.iter().map(|e| e.id).collect(),
            before_ids: ahead.iter().filter(|e| e.is_pending()).map(|e| e.id).collect(),
            playing_id: playing_id(playlist),
            fingerprints: region.iter().map(|e| (e.id, fingerprint(e))).collect(),
            from_utc: slots
                .first()
                .and_then(new_start)
                .or_else(|| region.first().and_then(|e| starts.get(&e.id).copied())),
            starts: slots.iter().filter_map(|s| Some((s.source.key(), new_start(s)?))).collect(),
            new_region: slots,
            added,
            removed: copies(removed),
            moved: copies(moved),
            retimed: retimed.into_iter().map(|(e, (timing, at))| (e.clone(), timing, at)).collect(),
            kept: foreign.lines.into_iter().map(|(e, why)| (e.clone(), why)).collect(),
            too_late,
            missing,
            frozen_dropped: copies(frozen_dropped),
            adopted: adopted.into_iter().map(|(k, id)| (ordered[k].clone(), id)).collect(),
            frozen,
            warnings,
            token,
        }
    }

    /// Fait le rapprochement dans la playlist `list` (sous son verrou), en une fois, avec les lignes entrantes `fresh` (par identifiant de ligne de log,
    /// identifiant de playlist deja pris). Faux, sans rien toucher, si l'antenne a bouge depuis la lecture : autre ligne a l'antenne, ligne glissee ou partie
    /// devant la suite, suite changee, ligne de la suite prechargee, retouchee ou sur le point de partir ; ou s'il manque une ligne entrante.
    pub fn apply<E: PlaylistRow + Clone>(&self, list: &mut Vec<E>, fresh: &HashMap<i64, E>, now_utc: DateTime) -> bool {
        if self.refusal.is_some() {
            return false;
        }
        let now = snapshot(list);
        let at = match self.after_id {
            None => 0,
            Some(after) => match now.iter().position(|e| e.id == after) {
                Some(k) => k + 1,
                None => return false,
            },
        };
        let Some(region) = now.get(at..at + self.region_ids.len()) else {
            return false;
        };
        let intact = |(e, id): (&PlaylistEntry, &i64)| {
            e.id == *id && e.status == EntryStatus::Queued && self.fingerprints.get(id) == Some(&fingerprint(e))
        };
        let before = now[..at].iter().filter(|e| e.is_pending()).map(|e| e.id);
        if !region.iter().zip(&self.region_ids).all(intact)
            || playing_id(&now) != self.playing_id
            || !before.eq(self.before_ids.iter().copied())
        {
            return false;
        }
        let imminent = now_utc + loaded_hour_regeneration::IMMINENT_GUARD;
        if region
            .first()
            .and_then(|e| project_starts(&now, now_utc).get(&e.id).copied())
            .is_some_and(|first| first < imminent)
        {
            return false;
        }
        let live: HashMap<i64, &E> = self.region_ids.iter().copied().zip(&list[at..]).collect();
        let line = |s: &Slot| match s.source {
            SlotSource::Reuse(id) => live.get(&id).copied().cloned(),
            SlotSource::New(row) => fresh.get(&row).cloned(),
        };
        let Some(mut next) = self.new_region.iter().map(line).collect::<Option<Vec<E>>>() else {
            return false;
        };
        for (e, s) in next.iter_mut().zip(&self.new_region) {
            e.write(|e| {
                e.timing = s.timing;
                e.fixed_time_utc = s.fixed_time_utc;
            });
        }
        list.splice(at..at + self.region_ids.len(), next);
        true
    }
}

fn joined<T: ToString>(items: impl Iterator<Item = T>) -> String {
    items.map(|i| i.to_string()).collect::<Vec<_>>().join(",")
}

fn label(e: &PlaylistEntry) -> String {
    media_delete_rules::label(Some(&e.artist), Some(&e.title))
}

/// Secondes entieres d'un ecart, au plus proche (au pair a egalite).
fn seconds(span: TimeDelta) -> i64 {
    (span.num_microseconds().unwrap_or_default() as f64 / 1e6).round_ties_even() as i64
}

/// Attente et debordement devant chaque heure imposee : ecart entre la fin de ce qui precede et le depart de la ligne.
fn edges(list: &[PlaylistEntry], now_utc: DateTime) -> HashMap<i64, (TimeDelta, TimeDelta)> {
    let starts = project_starts(list, now_utc);
    let mut edges = HashMap::new();
    let mut end = handover_utc(list, now_utc);
    for e in list.iter().filter(|e| e.is_pending()) {
        let Some(at) = starts.get(&e.id).copied() else { continue };
        if e.timing != EntryTiming::Normal {
            edges.insert(e.id, ((at - end).max(TimeDelta::zero()), (end - at).max(TimeDelta::zero())));
        }
        end = at.plus(e.air_length());
    }
    edges
}

/// Fin de l'heure `hour`, quand rien n'est encore prevu apres elle (heure suivante pas chargee).
fn end_of_hour(list: &[PlaylistEntry], hour: DateTime, now_utc: DateTime) -> Option<DateTime> {
    let last = list
        .iter()
        .rev()
        .find(|e| e.is_pending())
        .filter(|e| e.log_hour_utc == Some(hour))?;
    Some(project_starts(list, now_utc).get(&last.id)?.plus(last.air_length()))
}

/// Ce que le rapprochement change devant une heure imposee, sur les departs prevus (meme projection que [`project_starts`]) : un repere souple atteint plus tot
/// qu'avant attend en silence (un repere souple n'a pas de bouche-trou) ; une heure fixe atteinte plus tard qu'avant coupe ce qui joue. Seulement ce qui s'aggrave
/// par rapport a la playlist d'avant : l'operateur sait ce que son geste fera a l'antenne.
fn timing_warnings(
    before: &[PlaylistEntry],
    after: &[PlaylistEntry],
    hour: DateTime,
    now_utc: DateTime,
    local: &dyn Fn(DateTime) -> String,
) -> Vec<String> {
    let old = edges(before, now_utc);
    let now = edges(after, now_utc);
    let mut warnings = Vec::new();
    for e in after {
        let (Some((gap, overrun)), Some(at)) = (now.get(&e.id), e.fixed_time_utc) else {
            continue;
        };
        let (old_gap, old_overrun) = old.get(&e.id).copied().unwrap_or_default();
        let name = format!("« {} »", label(e));
        let at = local(at);
        let longer = *gap > old_gap + TOLERANCE;
        match e.timing {
            EntryTiming::Soft if longer => warnings.push(format!(
                "Silence d'environ {} s avant {name} (repère souple de {at}) : ce qui passe avant lui devient plus court. \
                 Complétez le LOG avant lui, ou retouchez la playlist après le rechargement.",
                seconds(*gap)
            )),
            EntryTiming::Hard if *overrun > old_overrun + TOLERANCE => warnings.push(format!(
                "L'heure fixe de {at} ({name}) coupera ce qui joue d'environ {} s : ce qui passe avant elle devient plus long.",
                seconds(*overrun)
            )),
            EntryTiming::Hard if longer => warnings.push(format!(
                "Trou d'environ {} s avant l'heure fixe de {at} ({name}) : silence à l'antenne si le bouche-trou ne trouve rien pour le combler. \
                 Complétez le LOG avant elle, ou retouchez la playlist après le rechargement.",
                seconds(*gap)
            )),
            _ => {}
        }
    }
    // Fin de l'heure : elle tombe plus tot qu'avant le top.
    let top = hour + TimeDelta::hours(1);
    if let Some(end) = end_of_hour(after, hour, now_utc).filter(|end| *end < top - TOLERANCE)
        && end_of_hour(before, hour, now_utc).is_none_or(|was| was > end + TOLERANCE)
    {
        warnings.push(format!(
            "L'heure finit vers {}, {} s avant le top de {} : silence jusqu'au top si rien ne s'y ajoute (heure suivante pas encore chargée). \
             Complétez le LOG, ou retouchez la playlist après le rechargement.",
            local(end),
            seconds(top - end),
            local(top)
        ));
    }
    warnings
}

/// Voix (ligne voice track) dont la voisine d'avant ou d'apres change : la voix etait calee sur elle.
fn voice_warnings(before: &[PlaylistEntry], after: &[PlaylistEntry]) -> Vec<String> {
    let around = |list: &[PlaylistEntry], i: usize| {
        let id = |e: &PlaylistEntry| (!e.is_command()).then_some(e.id);
        (list[..i].iter().rev().find_map(id), list[i + 1..].iter().find_map(id))
    };
    let titles: HashMap<i64, String> = before.iter().chain(after).map(|e| (e.id, label(e))).collect();
    let name = |id: Option<i64>| id.map_or_else(|| "rien".to_owned(), |id| format!("« {} »", titles[&id]));
    let mut warnings = Vec::new();
    for (i, v) in after.iter().enumerate() {
        if v.kind != ItemKind::Voicetrack || !(v.is_pending() || v.status == EntryStatus::Playing) {
            continue;
        }
        let Some(k) = before.iter().position(|e| e.id == v.id) else {
            continue;
        };
        let (old, new) = (around(before, k), around(after, i));
        if old != new {
            warnings.push(format!(
                "La voix « {} » était calée entre {} et {} : elle passera entre {} et {}. Réécoutez-la, ou déplacez-la dans la playlist.",
                v.title,
                name(old.0),
                name(old.1),
                name(new.0),
                name(new.1)
            ));
        }
    }
    warnings
}

/// Lignes de playlist que le log a retirees pendant que l'heure est chargee (`LogHourRow::dropped_entry_ids`), sans borne : ligne de log retiree ou remplacee, et
/// ligne non chargee (etat 0) retiree alors qu'elle portait deja l'identifiant de sa ligne de playlist (lien en attente pose par un rechargement coupe avant
/// d'ecrire le log). Seules ces lignes sortent au rechargement.
pub mod dropped_ids {
    use std::collections::HashSet;

    /// Dans l'ordre de la colonne, sans doublon.
    pub fn list(text: Option<&str>) -> Vec<i64> {
        let mut seen = HashSet::new();
        text.unwrap_or_default()
            .split(',')
            .filter_map(|part| part.trim().parse().ok())
            .filter(|id| seen.insert(*id))
            .collect()
    }

    pub fn read(text: Option<&str>) -> HashSet<i64> {
        list(text).into_iter().collect()
    }

    /// Colonne a ecrire, sans borne (aucune ligne retiree n'est oubliee) ; `None` sans identifiant.
    pub fn write(ids: impl IntoIterator<Item = i64>) -> Option<String> {
        let mut seen = HashSet::new();
        let ids: Vec<String> = ids.into_iter().filter(|id| seen.insert(*id)).map(|id| id.to_string()).collect();
        (!ids.is_empty()).then(|| ids.join(","))
    }
}
