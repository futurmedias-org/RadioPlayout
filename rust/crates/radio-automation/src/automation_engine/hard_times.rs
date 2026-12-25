//! Heures fixes (complement ADR-0011 du 2026-09-27) : prechargement, depart, regle des restes, bouche-trous.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use radio_audio::{AudioError, TimeSpan};
use radio_contracts::DateTime;
use radio_contracts::text::is_blank;

use super::core::{Brain, Core, duration};
use super::events::{EntryEventKind, GapFill, GapFillRequest};
use crate::actions::ActionFailure;
use crate::clock::DateTimeSpans;
use crate::playlist_model::{EntryOrigin, EntryRef, EntryStatus, EntryTiming, PlaylistEntry};
use crate::sync::{lock, spawn};

const MAX_FILLERS_PER_HARD: i32 = 8;
const MIN_LATE_GRACE: TimeSpan = TimeSpan::from_secs(1);

/// Ce que la regle des restes a fait des lignes placees devant une heure fixe.
#[derive(Default)]
pub(super) struct Cleared {
    skipped: Vec<EntryRef>,
    removed: Vec<EntryRef>,
    kept: Vec<EntryRef>,
}

fn quoted(titles: impl Iterator<Item = String>) -> String {
    titles.map(|t| format!("« {t} »")).collect::<Vec<_>>().join(", ")
}

impl Core {
    /// Precharge l'heure fixe dans un player : un slot libre, sinon un player precharge qui n'est pas encore parti.
    pub fn preload_hard(self: &Arc<Self>, brain: &mut Brain, hard: &EntryRef) -> Result<(), AudioError> {
        if self.slot_of(hard.id()).is_some() {
            return Ok(());
        }
        if let Some(slot) = self.acquire_slot(brain, hard, false)?
            && self.try_load(brain, &slot, hard, false)?
        {
            tracing::info!("Heure fixe {} prechargee : {hard}", self.hm(hard.fixed_time_utc()));
        }
        Ok(())
    }

    pub fn fire_hard(self: &Arc<Self>, brain: &mut Brain, hard: &EntryRef, now: DateTime) -> Result<(), AudioError> {
        let time = self.hm(hard.fixed_time_utc());
        // Retard tolere : la duree de l'element, au moins 1 s (une commande dure 0 ms : sans plancher, le moindre tour la sautait).
        let grace = hard.air_length().max(MIN_LATE_GRACE);
        if hard.hard_start_utc().is_none_or(|at| now.since(at) > grace) {
            // Heure fixe depassee de plus que sa propre duree (redemarrage, reprise tardive) : on ne la joue pas en retard, on la signale.
            return self.mark_skipped(hard, &format!("heure fixe {time} dépassée"), "playlist");
        }
        if hard.is_command() {
            return self.run_command_entry(hard); // commande a heure fixe : executee a l'heure, l'antenne ne bouge pas
        }
        let slot = match self.slot_of(hard.id()) {
            Some(slot) => slot,
            None => {
                // Pas prechargee (inseree au dernier moment, montage tardif) : un player est pris maintenant, jamais « pas de slot, on attend ».
                let Some(slot) = self.acquire_slot(brain, hard, true)? else {
                    // Tous les players jouent : l'heure est la, ce qui joue part en fondu et un player se libere au tour suivant.
                    for slot in self.slots().iter() {
                        if slot.read(|s| s.started && !s.cut_requested) {
                            self.cut_slot(brain, slot, self.options.hard_fade)?;
                        }
                    }
                    return Ok(());
                };
                if hard.is_hook_placeholder() && !self.prepare_hook(brain, hard, true)? {
                    if hard.is_pending() {
                        self.mark_skipped(hard, "extraits à venir : montage pas prêt à l'heure fixe", "hook")?;
                    }
                    return Ok(());
                }
                if !self.try_load(brain, &slot, hard, true)? {
                    return Ok(());
                }
                slot
            }
        };
        tracing::info!("Heure fixe {time} : {hard}");
        self.fade_all_playing(brain, self.options.hard_fade)?;
        self.start_slot(&slot, TimeSpan::ZERO)?;
        brain.fillers_for.remove(&hard.id());
        brain.filler_exhausted.remove(&hard.id());
        // Ce qui attend encore devant elle dans la liste n'a plus lieu d'etre.
        let cleared = self.playlist.mutate(|list| self.clear_before(list, hard, now));
        self.report_cleared(hard, &cleared)
    }

    /// Regle des restes, sous le verrou de la playlist : les lignes en attente placees avant l'heure fixe sont sautees (statut Skipped, note « sauté : heure fixe HH:mm », visibles
    /// dans l'historique) au lieu d'etre replacees apres elle (ce qui decalait toute l'heure suivante). Exceptions : les insertions a la main et les lignes a heure imposee plus
    /// tardive passent juste apres l'heure fixe, dans leur ordre ; un bouche-trou qui n'a pas servi est retire ; les lignes « Commande » restent (elles s'executent au depart de
    /// l'heure fixe, comme toute commande placee devant l'element qui part).
    pub fn clear_before(&self, list: &mut Vec<EntryRef>, hard: &EntryRef, now: DateTime) -> Cleared {
        let mut cleared = Cleared::default();
        let (id, fixed) = hard.with(|h| (h.id, h.fixed_time_utc));
        let position = |list: &[EntryRef]| list.iter().position(|e| e.id() == id);
        let Some(before) = position(list) else { return cleared };
        let note = format!("sauté : heure fixe {}", self.hm(fixed));
        for entry in list.iter().take(before) {
            let fate = entry.update(|e| {
                if !e.is_pending() || e.is_command() {
                    return None;
                }
                let later = e.timing != EntryTiming::Normal && e.fixed_time_utc.is_some_and(|f| Some(f) > fixed);
                if e.origin == EntryOrigin::Manual || later {
                    return Some(&mut cleared.kept);
                }
                if e.origin == EntryOrigin::Filler {
                    return Some(&mut cleared.removed);
                }
                e.status = EntryStatus::Skipped;
                e.note = Some(note.clone());
                e.ended_at_utc = Some(now);
                Some(&mut cleared.skipped)
            });
            if let Some(group) = fate {
                group.push(entry.clone());
            }
        }
        if cleared.kept.len() + cleared.removed.len() > 0 {
            list.retain(|e| !cleared.kept.iter().chain(&cleared.removed).any(|x| x.same(e)));
            let after = position(list).map_or(0, |i| i + 1);
            list.splice(after..after, cleared.kept.iter().cloned());
        }
        cleared
    }

    /// Libere les players des lignes sautees et journalise le tout.
    pub fn report_cleared(&self, hard: &EntryRef, cleared: &Cleared) -> Result<(), AudioError> {
        for entry in cleared.skipped.iter().chain(&cleared.removed) {
            if let Some(slot) = self.slots().iter().find(|s| s.holds(entry.id()) && !s.started()) {
                self.release(slot, "pour l'heure fixe")?; // statut deja « saute » : il reste tel quel
            }
        }
        let now = self.clock.utc_now();
        let time = self.hm(hard.fixed_time_utc());
        for entry in &cleared.skipped {
            self.raise_entry(EntryEventKind::Skipped, entry, now, TimeSpan::ZERO, None);
        }
        let count = cleared.skipped.len();
        if count > 0 {
            let titles = quoted(cleared.skipped.iter().take(5).map(EntryRef::title));
            let more = if count > 5 { ", …" } else { "" };
            let message = format!("Heure fixe {time} : {count} élément(s) encore en attente devant elle sauté(s) ({titles}{more})");
            self.raise_incident("playlist", message, Some(hard.id()));
        }
        if !cleared.removed.is_empty() {
            tracing::info!("Heure fixe {time} : {} bouche-trou(s) inutile(s) retire(s)", cleared.removed.len());
        }
        if !cleared.kept.is_empty() {
            tracing::info!(
                "Heure fixe {time} : {} insertion(s) a la main passent apres elle",
                cleared.kept.len()
            );
        }
        Ok(())
    }

    // ------------------------------------------------------------------ bouche-trou avant une heure fixe

    /// Fin projetee de ce qui passe avant l'heure fixe et trou jusqu'a son depart (`at`). Ce qui joue compte jusqu'a son segue, chaque player demarre pris en compte (pendant un
    /// enchainement, celui qui entre) ; un player en fondu demande ne compte plus.
    fn gap_before(&self, hard: &EntryRef, at: DateTime, now: DateTime) -> (DateTime, TimeSpan) {
        let playing = |s: &super::slots::Slot| {
            s.on_air()
                .filter(|_| !s.cut_requested())
                .map(|e| now.plus(s.remaining_to_segue(&e)))
        };
        let mut cursor = self.slots().iter().filter_map(|s| playing(s)).fold(now, DateTime::max);
        let id = hard.id();
        self.playlist.with(|list| {
            for entry in list.iter().take_while(|e| e.id() != id) {
                entry.with(|e| {
                    if !e.is_pending() || e.is_command() {
                        return;
                    }
                    if let Some(soft) = e.fixed_time_utc.filter(|_| e.timing == EntryTiming::Soft) {
                        cursor = cursor.max(soft);
                    }
                    cursor = cursor.plus(e.air_length());
                });
            }
        });
        (cursor, at.since(cursor))
    }

    /// Demande un bouche-trou quand un trou d'au moins `gap_fill_min` est prevu avant l'heure fixe et qu'il commence dans moins de `hard_preload` : la suite rendue est inseree
    /// juste avant l'heure fixe, enchainee comme des elements normaux, et le dernier est coupe en fondu par elle. Une suite qui ne couvre pas tout le trou est completee par une
    /// nouvelle demande quand le reste approche.
    pub fn request_filler_if_needed(self: &Arc<Self>, brain: &Brain, hard: &EntryRef, at: DateTime, now: DateTime) {
        let Some(filler) = lock(&self.gap_filler).clone() else { return };
        let id = hard.id();
        if self.filler_pending.load(Ordering::Acquire)
            || brain.filler_exhausted.contains(&id)
            || brain.fillers_for.get(&id).is_some_and(|n| *n >= MAX_FILLERS_PER_HARD)
        {
            return;
        }
        let (gap_start, gap) = self.gap_before(hard, at, now);
        if gap < self.options.gap_fill_min || gap_start.since(now) > self.options.hard_preload {
            return;
        }
        let ask = GapFillRequest {
            gap,
            gap_start_utc: gap_start,
            hard_time_utc: at,
        };
        self.filler_pending.store(true, Ordering::Release);
        let core = self.clone();
        spawn("Bouche-trou", false, move || {
            let reply = catch_unwind(AssertUnwindSafe(|| filler(&ask))).unwrap_or_else(|_| Err("".into()));
            core.enqueue(move |core, brain| {
                core.on_filler(brain, id, reply);
                Ok(())
            });
        });
    }

    fn on_filler(&self, brain: &mut Brain, hard_id: i64, reply: Result<Option<GapFill>, ActionFailure>) {
        self.filler_pending.store(false, Ordering::Release);
        let hard = self
            .playlist
            .with(|list| list.iter().find(|e| e.id() == hard_id && e.is_pending()).cloned());
        let Some(hard) = hard else { return };
        let time = self.hm(hard.fixed_time_utc());
        let (fill, why) = match reply {
            Ok(fill) => (fill.unwrap_or_default(), String::new()),
            Err(error) => (GapFill::default(), error.to_string()),
        };
        if fill.entries.is_empty() {
            brain.filler_exhausted.insert(hard_id);
            let why = if why.is_empty() { why } else { format!(" ({why})") };
            let message = format!("Trou avant l'heure fixe {time} : aucun bouche-trou disponible{why}");
            self.raise_incident("playlist", message, Some(hard_id));
            return;
        }
        let Some(at) = hard.hard_start_utc() else { return };
        let (_, gap) = self.gap_before(&hard, at, self.clock.utc_now());
        if gap < self.options.gap_fill_min {
            return; // comble entre-temps (insertion, chargement d'heure)
        }
        let note = format!("bouche-trou avant l'heure fixe {time}");
        let mut added = Vec::with_capacity(fill.entries.len());
        for entry in fill.entries {
            let line = PlaylistEntry {
                origin: EntryOrigin::Filler,
                timing: EntryTiming::Normal,
                fixed_time_utc: None,
                status: EntryStatus::Queued,
                note: Some(note.clone()),
                ..entry
            };
            // Chaque element juste avant l'heure fixe : l'ordre de la suite est conserve.
            let Some(line) = self.playlist.insert_before(hard_id, line) else {
                break;
            };
            added.push(line);
        }
        let Some(first) = added.first().map(EntryRef::id) else { return };
        *brain.fillers_for.entry(hard_id).or_default() += 1;
        let total: TimeSpan = added.iter().map(EntryRef::air_length).sum();
        let source = fill.source.filter(|s| !is_blank(Some(s))).map(|s| s + ", ").unwrap_or_default();
        let count = added.len();
        let titles = quoted(added.iter().take(3).map(EntryRef::title)) + if count > 3 { ", …" } else { "" };
        let gap = duration(gap);
        tracing::info!(
            "Bouche-trou ({source}{count} titre(s), {}) avant l'heure fixe {time} : trou de {gap} ({titles})",
            duration(total)
        );
        let s = if count > 1 { "s" } else { "" };
        let message = format!("Bouche-trou ({source}{count} titre{s}) avant l'heure fixe {time} : trou de {gap} ({titles})");
        self.raise_incident("playlist", message, Some(first));
    }
}
