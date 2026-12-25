//! Players : prechargement, depart, liberation ; lignes « Commande » (ADR-0030) et lignes sautees.

use std::sync::Arc;
use std::time::Duration;

use radio_audio::{AudioError, FadeCurve, TimeSpan};
use radio_contracts::{CuePointsDto, DateTime};

use super::core::{Brain, Core, first_pending, ms, not_yet_due, player_item};
use super::events::EntryEventKind;
use super::slots::Slot;
use crate::playlist_model::{EntryRef, EntryStatus, EntryTiming, PlayoutMode};
use crate::sync::{lock, spawn};

/// Temps laisse a un montage d'extraits demande au dernier moment.
pub(super) const BLOCKING_HOOK: Duration = Duration::from_millis(1500);

/// Un depart automatique plus proche que cela est imminent : on ne touche plus au player arme.
pub(super) const SEGUE_GUARD: TimeSpan = TimeSpan::from_millis(300);

impl Core {
    /// Charge un element dans un slot si c'est possible maintenant (jamais une commande ; montage des extraits pret ; fichier present).
    pub fn try_load(
        self: &Arc<Self>,
        brain: &mut Brain,
        slot: &Arc<Slot>,
        entry: &EntryRef,
        blocking_hook: bool,
    ) -> Result<bool, AudioError> {
        if entry.is_command() {
            return Ok(false); // executee quand son tour vient
        }
        if entry.is_hook_placeholder() && !self.prepare_hook(brain, entry, blocking_hook)? {
            return Ok(false);
        }
        if self.file_is_missing(entry) {
            if brain.reported_missing.insert(entry.id()) {
                self.mark_skipped(entry, &format!("fichier manquant : {}", entry.file_path()), "fichier")?;
            }
            return Ok(false);
        }
        self.load(brain, slot, entry)?;
        Ok(true)
    }

    pub fn load(&self, brain: &mut Brain, slot: &Arc<Slot>, entry: &EntryRef) -> Result<(), AudioError> {
        // La voix et la baisse de l'element precedent du slot ne le suivent pas (une voix qui finit seule continue sur son propre player).
        slot.drop_overlay()?;
        slot.clear_duck(false)?;
        self.load_player(slot, entry)?;
        self.prepare_overlay_if_waiting(brain, slot, entry)
    }

    fn load_player(&self, slot: &Slot, entry: &EntryRef) -> Result<(), AudioError> {
        let item = entry.with(|e| player_item(e, TimeSpan::ZERO));
        slot.write(|s| {
            s.entry = Some(entry.clone());
            s.started = false;
            s.cut_requested = false;
            s.segue_missed = false;
            s.start_offset = TimeSpan::ZERO;
            s.restart_start = false;
            s.resume_gap = TimeSpan::ZERO;
            s.resume_note = None;
        });
        entry.set_status(EntryStatus::Loaded);
        slot.player.set_gain(1.0)?; // le fader de deck ne survit pas a l'element
        slot.player.load(item)
    }

    fn prepare_overlay_if_waiting(&self, brain: &mut Brain, slot: &Arc<Slot>, entry: &EntryRef) -> Result<(), AudioError> {
        if slot.read(|s| !s.started && s.entry.as_ref().is_some_and(|e| e.same(entry))) {
            self.prepare_overlay(brain, slot, entry)?;
        }
        Ok(())
    }

    /// Voir [`AutomationEngine::update_cues`](super::AutomationEngine::update_cues).
    pub fn update_cues(
        self: &Arc<Self>,
        entry_id: i64,
        cues: &CuePointsDto,
        fade_out_ms: Option<i32>,
        without_loop: bool,
    ) -> Result<(), String> {
        if !self.playlist.update_cues(entry_id, cues, fade_out_ms) {
            return Err("Élément introuvable ou déjà joué.".to_owned());
        }
        let Some(slot) = self.slot_of(entry_id) else { return Ok(()) };
        let Some(entry) = slot.entry() else { return Ok(()) };
        if slot.started() {
            let (segue, fade) = entry.with(|e| (e.next_start_ms(), if e.cues.segue_ms.is_none() { 0 } else { e.fade_out_ms }));
            slot.player.set_segue(Some(ms(segue)));
            slot.player.set_fade_out(ms(fade));
            tracing::info!("Marqueurs a chaud sur {entry} : segue {segue} ms, fondu {fade} ms");
            return Ok(());
        }
        // Rechargee avec les nouveaux marqueurs ; la reserve de voix n'appartient qu'a la boucle : sans boucle (simulation), tout se fait ici.
        let reload = || -> Result<(), AudioError> {
            if without_loop && let Ok(mut brain) = self.brain.try_lock() {
                return self.load(&mut brain, &slot, &entry);
            }
            let before = slot.clone();
            self.enqueue(move |_, _| {
                before.drop_overlay()?;
                before.clear_duck(false)
            });
            self.load_player(&slot, &entry)?;
            let (slot, entry) = (slot.clone(), entry.clone());
            self.enqueue(move |core, brain| core.prepare_overlay_if_waiting(brain, &slot, &entry));
            Ok(())
        };
        reload().map_err(|e| e.to_string())
    }

    pub fn start_slot(&self, slot: &Slot, fade_in: TimeSpan) -> Result<(), AudioError> {
        let Some(entry) = slot.entry() else { return Ok(()) };
        // Depart a la main (PLAY NEXT, heure fixe, reprise) : pas de baisse sous un VT voisin, la voix qui la justifiait est coupee.
        slot.clear_duck(false)?;
        slot.write(|s| s.started = true);
        entry.set_status(EntryStatus::Playing); // engage des maintenant : le backtiming ne le deplacera plus (started_at_utc vient du thread audio)
        self.mark_started();
        if fade_in > TimeSpan::ZERO {
            slot.player.play_with_fade_in(fade_in, FadeCurve::Logarithmic)
        } else {
            slot.player.play()
        }
    }

    /// `fade` : duree du fondu de ce qui joue ; `None` = ce qui joue n'est pas touche.
    pub fn start_next_now(self: &Arc<Self>, brain: &mut Brain, fade: Option<TimeSpan>, reason: &str) -> Result<(), AudioError> {
        loop {
            self.run_leading_commands(brain)?; // les « Commande » en tete de liste s'executent d'abord, sans prendre l'antenne
            let now = self.clock.utc_now();
            // Une commande gardee pour son heure ne bloque rien.
            let next = self
                .playlist
                .with(|list| list.iter().find(|e| e.is_pending() && !self.waits_for_its_time(brain, e)).cloned());
            let Some(next) = next else {
                tracing::warn!("{reason} : playlist vide");
                return Ok(());
            };
            if self.mode() == PlayoutMode::Auto
                && let Some(due) = not_yet_due(&next, now)
            {
                // AUTO : une heure fixe ou souple ne part jamais avant son heure, meme sur PLAY NEXT (en ASSIST / LIVE, PLAY NEXT prime). Ce qui joue est coupe si demande ; le trou
                // jusqu'a l'heure est comble par le bouche-trou, l'heure fixe part a l'heure.
                if let Some(fade) = fade {
                    self.fade_all_playing(brain, fade)?;
                }
                self.mark_started();
                tracing::info!(
                    "{reason} : « {} » attend son heure ({}), rien ne part avant en AUTO",
                    next.title(),
                    self.hm(Some(due))
                );
                return Ok(());
            }
            let slot = match self.slot_of(next.id()) {
                Some(slot) => slot,
                None => {
                    let free = match self.acquire_slot(brain, &next, false)? {
                        Some(free) => Some(free),
                        None => {
                            let usable =
                                |s: &&Arc<Slot>| s.read(|s| !s.started && s.entry.as_ref().is_none_or(|e| e.timing() != EntryTiming::Hard));
                            self.slots().iter().find(usable).cloned()
                        }
                    };
                    let Some(free) = free else {
                        tracing::warn!("{reason} : aucun player libre");
                        return Ok(());
                    };
                    if next.is_hook_placeholder() && !self.prepare_hook(brain, &next, true)? {
                        if next.is_pending() {
                            self.mark_skipped(&next, "extraits à venir : montage pas prêt au lancement", "hook")?;
                        }
                        continue; // l'element suivant prend sa place
                    }
                    if self.file_is_missing(&next) {
                        return self.mark_skipped(&next, &format!("fichier manquant : {}", next.file_path()), "fichier");
                    }
                    if free.read(|s| s.entry.is_some() && !s.started) {
                        self.release(&free, "pour l'heure fixe")?;
                    }
                    self.load(brain, &free, &next)?;
                    free
                }
            };
            if let Some(fade) = fade {
                self.fade_all_playing(brain, fade)?;
            }
            return self.start_slot(&slot, TimeSpan::ZERO);
        }
    }

    /// Trouve un player pour `target` : un slot libre, sinon le player precharge (pas encore parti) dont l'element est le plus loin dans la liste ; celui-ci est libere et son
    /// element redevient en attente (rien n'est perdu). Jamais un player qui tient une heure fixe, ni un player arme dont le segue est imminent ou passe (il est peut-etre deja en
    /// train de partir). `force` (heure fixe due) : si tous les players jouent, un player en fondu est coupe sec pour le tour suivant.
    pub fn acquire_slot(self: &Arc<Self>, brain: &mut Brain, target: &EntryRef, force: bool) -> Result<Option<Arc<Slot>>, AudioError> {
        let slots = self.slots();
        if let Some(free) = slots.iter().find(|s| s.is_free()) {
            return Ok(Some(free.clone()));
        }
        let ids: Vec<i64> = self.playlist.with(|list| list.iter().map(EntryRef::id).collect());
        let rank = |id| ids.iter().rposition(|x| *x == id).unwrap_or(usize::MAX);
        let mut best = None;
        for slot in slots.iter() {
            let Some(entry) = reclaimable(&slots, slot).filter(|e| e.id() != target.id()) else {
                continue;
            };
            let rank = rank(entry.id());
            if best.as_ref().is_none_or(|(_, r)| rank > *r) {
                best = Some((slot, rank));
            }
        }
        if let Some((slot, _)) = best {
            self.release(slot, "pour l'heure fixe")?;
            return Ok(Some(slot.clone()));
        }
        if force && let Some(fading) = slots.iter().find(|s| s.read(|s| s.started && s.cut_requested)) {
            tracing::warn!("Aucun player libre pour {target} : fondu en cours coupe sec");
            self.cut_slot(brain, fading, TimeSpan::ZERO)?;
        }
        Ok(None)
    }

    /// Player pour `target` quand aucun n'est libre : le player precharge (pas encore parti, pas une heure fixe, pas arme a quelques millisecondes de son segue) dont l'element passe
    /// apres lui dans la liste — le plus loin d'abord, ou hors des prochains elements a precharger. `None` si tous les elements precharges passent avant lui (ordre normal : rien a
    /// liberer).
    pub fn reclaim_for(&self, slots: &[Arc<Slot>], target: &EntryRef, pending: &[EntryRef]) -> Result<Option<Arc<Slot>>, AudioError> {
        let Some(target_rank) = pending.iter().position(|p| p.id() == target.id()) else {
            return Ok(None);
        };
        let mut best = None;
        let mut best_rank = target_rank;
        for slot in slots {
            let Some(entry) = reclaimable(slots, slot) else { continue };
            // Plus parmi les prochains elements : le premier a liberer.
            let rank = pending.iter().position(|p| p.id() == entry.id()).unwrap_or(usize::MAX);
            if rank > best_rank {
                best = Some((slot, entry));
                best_rank = rank;
            }
        }
        let Some((slot, moved)) = best else { return Ok(None) };
        self.release(slot, &format!("pour {target}, passe avant lui"))?;
        tracing::debug!("Prechargement reordonne : {moved} cede son player a {target}");
        Ok(Some(slot.clone()))
    }

    /// Libere un player precharge : desarme, depart en attente annule, l'element redevient en attente.
    pub fn release(&self, slot: &Slot, reason: &str) -> Result<(), AudioError> {
        let Some(entry) = slot.entry() else { return Ok(()) };
        for other in self.slots().iter().filter(|o| o.plays_next(slot)) {
            other.player.arm_next(None);
        }
        slot.player.stop()?; // le player ne joue pas : annule seulement un depart en attente, aucun evenement
        slot.drop_overlay()?; // sa voix prechargee aussi
        slot.clear_duck(false)?;
        slot.write(|s| {
            s.entry = None;
            s.started = false;
            s.cut_requested = false;
            s.segue_missed = false;
        });
        self.playlist.mutate(|_| {
            entry.update(|e| {
                if e.status == EntryStatus::Loaded {
                    e.status = EntryStatus::Queued;
                }
            });
        });
        tracing::info!("Player libere {reason} : {entry} redevient en attente");
        Ok(())
    }

    /// `note` sert aussi de texte a l'incident.
    pub fn mark_skipped(&self, entry: &EntryRef, note: &str, incident_kind: &str) -> Result<(), AudioError> {
        let id = entry.id();
        self.playlist.mutate(|list| {
            let line = list.iter().find(|e| e.id() == id).filter(|e| e.is_pending());
            if let Some(line) = line {
                line.update(|e| {
                    e.status = EntryStatus::Skipped;
                    e.note = Some(note.to_owned());
                    e.ended_at_utc = Some(self.clock.utc_now());
                });
            }
        });
        if let Some(slot) = self.slot_of(id) {
            if slot.started() {
                slot.drop_overlay()?;
                slot.clear_duck(false)?;
                slot.write(|s| {
                    s.entry = None;
                    s.started = false;
                });
                slot.player.stop()?;
            } else {
                self.release(&slot, "pour l'heure fixe")?; // desarme aussi le player a l'antenne qui l'aurait enchaine
            }
        }
        self.raise_incident(incident_kind, note.to_owned(), Some(id));
        self.raise_entry(EntryEventKind::Skipped, entry, self.clock.utc_now(), TimeSpan::ZERO, None);
        Ok(())
    }

    // ------------------------------------------------------------------ lignes « Commande » (ADR-0030)

    pub fn waits_for_its_time(&self, brain: &Brain, entry: &EntryRef) -> bool {
        !brain.commands_at_their_time.is_empty()
            && entry.with(|e| {
                e.is_command()
                    && brain.commands_at_their_time.contains(&e.id)
                    && e.hard_start_utc().is_some_and(|h| self.clock.utc_now() < h)
            })
    }

    /// Execute les commandes en attente placees avant l'element qui vient de demarrer (elles etaient « entre » les deux).
    pub fn run_commands_before(self: &Arc<Self>, brain: &Brain, started_id: i64) -> Result<(), AudioError> {
        let due: Vec<EntryRef> = self.playlist.with(|list| {
            let before = list.iter().take_while(|e| e.id() != started_id);
            let due = before.filter(|e| e.with(|e| e.is_pending() && e.is_command()) && !self.waits_for_its_time(brain, e));
            due.cloned().collect()
        });
        due.iter().try_for_each(|command| self.run_command_entry(command))
    }

    /// Execute les commandes en tete de la zone en attente, jusqu'au premier element jouable.
    pub fn run_leading_commands(self: &Arc<Self>, brain: &Brain) -> Result<(), AudioError> {
        for _ in 0..100 {
            match self.playlist.with(|list| first_pending(list)) {
                Some(first) if first.is_command() && !self.waits_for_its_time(brain, &first) => self.run_command_entry(&first)?,
                _ => return Ok(()),
            }
        }
        Ok(())
    }

    /// Une commande : marquee jouee a l'instant (0 ms d'antenne), evenements Started / Ended emis, actions lancees hors du tour ; sans executeur, sautee avec incident.
    pub fn run_command_entry(self: &Arc<Self>, entry: &EntryRef) -> Result<(), AudioError> {
        let Some(runner) = lock(&self.command_runner).clone() else {
            return self.mark_skipped(entry, "commande : aucun exécuteur d'actions sur ce poste", "commande");
        };
        let now = self.clock.utc_now();
        let id = entry.id();
        let played = |line: &EntryRef| {
            line.update(|e| {
                e.status = EntryStatus::Played;
                e.started_at_utc = Some(now);
                e.ended_at_utc = Some(now);
                e.note = Some("commande exécutée".to_owned());
            });
        };
        let taken = self.playlist.mutate(|list| {
            let line = list.iter().find(|e| e.id() == id).filter(|e| e.is_pending());
            line.map(played).is_some()
        });
        if !taken {
            return Ok(());
        }
        let copy = EntryRef::new(entry.snapshot());
        played(&copy);
        self.raise_entry(EntryEventKind::Started, &copy, now, TimeSpan::ZERO, None);
        self.raise_entry(EntryEventKind::Ended, &copy, now, TimeSpan::ZERO, None);
        let (title, text) = entry.with(|e| (e.title.clone(), e.command_text().to_owned()));
        tracing::info!("Commande #{id} « {title} » : {text}");
        let core = self.clone();
        spawn("Commande", false, move || {
            if let Err(error) = runner(&text) {
                core.raise_incident("commande", format!("« {title} » : {error}"), Some(id));
            }
        });
        Ok(())
    }

    /// Vrai si la ligne est deja engagee a l'antenne : voir [`AutomationEngine::is_committed`](super::AutomationEngine::is_committed).
    pub fn is_committed(&self, entry_id: i64) -> bool {
        let slots = self.slots();
        slots.iter().filter(|s| s.holds(entry_id)).any(|slot| {
            slot.started()
                || slots.iter().any(|other| {
                    let Some(entry) = other.on_air().filter(|_| !Arc::ptr_eq(other, slot) && other.plays_next(slot)) else {
                        return false;
                    };
                    other.read(|s| s.cut_requested || s.segue_missed) || other.remaining_to_segue(&entry) < SEGUE_GUARD
                })
        })
    }

    pub fn is_due_hard(&self, entry: &EntryRef, now: DateTime) -> bool {
        entry.with(|e| e.is_pending() && !e.is_command() && e.timing == EntryTiming::Hard && e.hard_start_utc().is_some_and(|h| h <= now))
    }
}

/// La ligne d'un player precharge qu'on peut reprendre : pas partie, pas une heure fixe, pas sur le point d'etre enchainee.
fn reclaimable(slots: &[Arc<Slot>], slot: &Slot) -> Option<EntryRef> {
    let entry = slot.read(|s| s.entry.clone().filter(|_| !s.started))?;
    (!slot.is_playing() && entry.timing() != EntryTiming::Hard && !segue_imminent(slots, slot)).then_some(entry)
}

/// Vrai si un player a l'antenne est arme sur ce slot et que son segue tombe dans moins de 300 ms (ou est deja passe).
fn segue_imminent(slots: &[Arc<Slot>], target: &Slot) -> bool {
    slots
        .iter()
        .filter(|o| o.plays_next(target))
        .any(|o| o.on_air().is_some_and(|e| o.remaining_to_segue(&e) < SEGUE_GUARD))
}
