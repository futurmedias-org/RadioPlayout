//! Reprises : a l'heure courante, et apres un redemarrage du processus (complements ADR-0008 du 2026-10-03 et ADR-0051 du 2026-11-08).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use radio_audio::{AudioError, TimeSpan};
use radio_contracts::text::{is_blank, len, truncate};
use radio_contracts::{DateTime, ItemKind};

use super::core::{Brain, Core, duration, is_hard_gate, not_yet_due, player_item};
use super::events::EntryEventKind;
use crate::backtiming;
use crate::clock::{DateTimeSpans, mm_ss};
use crate::playlist_model::{EntryRef, EntryStatus, EntryTiming, PlaylistEntry};

/// Note d'une ligne passee pendant un arret du serveur, pendant que la suite continuait sur le flux de secours.
pub(super) const PASSED_DURING_STOP_NOTE: &str = "passé pendant l'arrêt (flux de secours)";
const PASSED_DURING_STOP_INCIDENT: &str = "Passé pendant l'arrêt (flux de secours)";

/// Une ligne passee pendant l'arret, telle qu'elle etait a cet instant.
struct Passed {
    entry: PlaylistEntry,
    at: DateTime,
    detail: Option<&'static str>,
}

fn pass(passed: &mut Vec<Passed>, entry: &EntryRef, at: DateTime, detail: Option<&'static str>, now: DateTime) {
    entry.update(|e| {
        e.status = EntryStatus::Skipped;
        e.note = Some(match detail {
            None => PASSED_DURING_STOP_NOTE.to_owned(),
            Some(detail) => format!("{PASSED_DURING_STOP_NOTE} : {detail}"),
        });
        e.ended_at_utc = Some(now);
        passed.push(Passed {
            entry: e.clone(),
            at,
            detail,
        });
    });
}

/// Pourquoi et d'ou la ligne interrompue reprend, ou non.
struct Interrupted {
    entry: EntryRef,
    elapsed: TimeSpan,
    /// Duree de l'arret, si elle est connue.
    gap: Option<TimeSpan>,
    refusal: Option<String>,
}

pub(super) enum Restart {
    /// La ligne interrompue a repris.
    Resumed,
    /// Rien n'a repris ; instant du segue de la ligne interrompue, d'ou la suite a continue sur le flux de secours.
    NotResumed(Option<DateTime>),
}

impl Core {
    /// Reprise a l'heure courante. Une heure fixe deja due (la derniere de la liste) fait foi : ce qui attend devant elle est traite comme a son depart (regle des restes), l'antenne
    /// reprend dans elle ou apres elle. Une heure fixe (ou souple) encore a venir n'est jamais demarree en avance, meme par la reprise de secours du serveur : le moteur attend son
    /// heure (prechargement, bouche-trou, depart a l'heure exacte).
    ///
    /// `continued_from_utc` (reprise apres redemarrage quand la suite a continue sur le flux de secours) : la suite est projetee depuis cet instant (segue de la ligne interrompue) et
    /// non depuis maintenant. Ce qui y est passe avant maintenant est note « passé pendant l'arrêt » (ni depart, ni as-run : le secours n'ecrit rien ; un incident par ligne, avec
    /// son type) ; une ligne dont il resterait moins que `restart_minimum` passe aussi, comme la ligne interrompue ; celle a l'antenne reprend a sa position avec le fondu court de
    /// la reprise, et son as-run ne compte que ce que ce moteur diffuse (comme le trou d'une ligne reprise). Comme sur le secours, des extraits a venir et un fichier absent ne
    /// prennent aucun temps ; une commande n'est jamais la ligne reprise : passee si son heure (ou son tour) l'est, sinon en attente, a son heure si elle en porte une.
    pub fn resume(
        self: &Arc<Self>,
        brain: &mut Brain,
        fade_in: TimeSpan,
        continue_on_air: bool,
        continued_from_utc: Option<DateTime>,
    ) -> Result<(), AudioError> {
        let now = self.clock.utc_now();
        let continued = continued_from_utc.is_some();
        let origin = continued_from_utc.filter(|from| *from < now).unwrap_or(now);
        if continue_on_air {
            // Reprise du serveur apres un studio (rendu d'antenne ou studio perdu) : la veille chaude a suivi la playlist en temps reel. Ce qu'elle joue est deja a la bonne
            // position : il continue, rien ne part par-dessus (avant : le suivant partait en plus).
            let live = self.most_on_air(&self.slots(), |s| !s.cut_requested() && s.is_playing());
            if let Some((slot, entry)) = live {
                self.mark_started();
                let position = duration(slot.position());
                self.playlist.mutate(|_| entry.set_note("reprise : déjà à l'antenne".to_owned()));
                tracing::info!("Reprise d'antenne : {entry} deja a l'antenne a {position}, il continue");
                let message = format!(
                    "Reprise d'antenne : « {} » déjà à l'antenne à {position}, il continue",
                    entry.title()
                );
                self.raise_incident("reprise", message, Some(entry.id()));
                return Ok(());
            }
        }

        let options = self.backtiming_options();
        let mut passed = Vec::new(); // suite continuee : ce qui est passe pendant l'arret (incidents de reprise)
        let mut target = None;
        let cleared = self.playlist.mutate(|list| {
            let due_hard = list.iter().rfind(|e| self.is_due_hard(e, now)).cloned();
            if continued {
                self.pass_what_the_secours_skips(list, origin, now, &mut passed);
            }
            if let Some(hard) = due_hard.as_ref().filter(|_| continued) {
                // Ce qui est parti avant l'heure fixe a ete diffuse pendant l'arret (coupe par elle au besoin) : passe, et non garde pour apres elle (une insertion a la main
                // n'est pas rejouee apres le top). Ce qui partait apres elle suit la regle des restes, comme sur le secours a l'heure fixe.
                backtiming::compute(list, origin, None, &options);
                let hard_at = hard.hard_start_utc();
                for entry in list.iter().take_while(|e| !e.same(hard)) {
                    let at = entry.with(|e| {
                        e.scheduled_at_utc
                            .filter(|s| e.is_pending() && !e.is_command() && Some(*s) < hard_at)
                    });
                    if let Some(at) = at {
                        pass(&mut passed, entry, at, None, now);
                    }
                }
            }
            let cleared = due_hard.map(|hard| (self.clear_before(list, &hard, now), hard));
            backtiming::compute(list, origin, None, &options);
            for entry in list.iter().filter(|e| e.is_pending()) {
                let (start, hard) = entry.with(|e| {
                    let hard = e.hard_start_utc().filter(|_| e.timing == EntryTiming::Hard);
                    (e.scheduled_at_utc.unwrap_or(now), hard)
                });
                let end = start.plus(entry.air_length());
                if continued && entry.is_command() {
                    // Une commande ne se reprend jamais (0 ms, jamais dans un player). Son heure, ou son tour (le depart de la ligne qui la suit), est passe pendant l'arret : pas
                    // rejouee en retard (le secours n'execute rien). A venir : en attente, a son heure si elle en porte une (pas au depart de la ligne reprise, qui n'est pas son
                    // tour), sinon au depart de la ligne qui la suit.
                    let at = hard.unwrap_or(start);
                    if at <= now {
                        pass(&mut passed, entry, at, Some("commande non exécutée"), now);
                    } else if entry.timing() == EntryTiming::Hard {
                        brain.commands_at_their_time.insert(entry.id());
                    }
                    continue;
                }
                // Suite continuee : une fin de quelques secondes n'est pas relancee en fondu (meme regle que la ligne interrompue), la suivante part.
                let tail = continued && start < now && end > now && end.since(now) < self.options.restart_minimum;
                if end <= now || tail {
                    if continued {
                        pass(&mut passed, entry, start, None, now);
                    } else {
                        entry.update(|e| {
                            e.status = EntryStatus::Skipped;
                            e.note = Some("dépassé à la reprise".to_owned());
                            e.ended_at_utc = Some(now);
                        });
                    }
                    continue;
                }
                target = Some((entry.clone(), now.since(start).max(TimeSpan::ZERO)));
                break;
            }
            cleared
        });
        if let Some((cleared, hard)) = &cleared {
            self.report_cleared(hard, cleared)?;
        }
        for slot in self.slots().iter() {
            if !slot.started() && slot.entry().is_some_and(|e| e.is_done()) {
                self.release(slot, "pour l'heure fixe")?; // lignes depassees encore prechargees
            }
        }

        // Une trace par ligne passee, avec son type : une pub jouee par le secours n'a pas d'as-run ; l'incident, lui, est ecrit en base par le serveur.
        passed.sort_by_key(|p| p.at);
        for p in &passed {
            let detail = p.detail.map(|d| format!(", {d}")).unwrap_or_default();
            let message = format!(
                "{PASSED_DURING_STOP_INCIDENT} : {} « {} », prévu à {}{detail}",
                kind_label(p.entry.kind),
                who(&p.entry),
                self.hm(Some(p.at))
            );
            self.raise_incident("reprise", message, Some(p.entry.id));
        }
        let titles: Vec<&str> = passed
            .iter()
            .filter(|p| p.detail.is_none())
            .map(|p| p.entry.title.as_str())
            .collect();
        let passed_text = passed_during_stop(&titles);

        let Some((target, elapsed)) = target else {
            // L'antenne est prise mais la playlist est vide (log pas encore charge, premiere mise en service) : le prochain element ajoute demarre tout seul (« reprise apres
            // trou »), sans attendre une nouvelle commande.
            self.mark_started();
            let message = format!("rien à reprendre : playlist vide, démarrage automatique du prochain élément{passed_text}");
            self.raise_incident("reprise", message, None);
            return Ok(());
        };
        let (id, title) = target.with(|e| (e.id, e.title.clone()));
        if let Some(due) = not_yet_due(&target, now) {
            // Jamais une heure fixe ou souple en avance (la reprise de secours du 25/09 lancait le top de 20:00 a 19:59:53).
            self.mark_started();
            let due = self.hm(Some(due));
            tracing::info!("Reprise d'antenne : {target} attend son heure ({due})");
            let message = format!("Reprise d'antenne : « {title} » attend son heure ({due}), rien ne part avant{passed_text}");
            self.raise_incident("reprise", message, Some(id));
            return Ok(());
        }

        if target.is_hook_placeholder() && target.is_pending() {
            // Pas encore un fichier : montage maintenant (comme PLAY NEXT). En C#, « hook:N » etait charge tel quel : « fichier illisible », et l'element etait perdu.
            let ready = self.prepare_hook(brain, &target, true)?;
            if !ready || target.with(|e| e.air_length()) <= elapsed {
                // Pas de montage, ou plus court que le retard : la reprise se refait sans lui.
                if target.is_pending() {
                    self.mark_skipped(&target, "extraits à venir : montage pas prêt à la reprise", "hook")?;
                }
                return self.resume(brain, fade_in, continue_on_air, continued_from_utc);
            }
        }

        // Suite continuee, au milieu d'une ligne : le debut est passe pendant l'arret (sur le secours) ; fondu court de la reprise, as-run sans ce debut.
        let joined = continued && elapsed > TimeSpan::ZERO;
        let slot = match self.slot_of(id) {
            Some(slot) => slot,
            None => match self.acquire_slot(brain, &target, false)? {
                Some(slot) => slot,
                None => {
                    let slots = self.slots();
                    let free = slots.iter().find(|s| s.entry_id().is_none()).or_else(|| slots.first());
                    let Some(slot) = free else {
                        return Err(AudioError::InvalidOperation(
                            "aucun player : le moteur n'est pas demarre".to_owned(),
                        ));
                    };
                    slot.clone()
                }
            },
        };
        if slot.started() {
            slot.drop_overlay()?;
            slot.player.stop()?;
        } else if slot.entry_id().is_some_and(|held| held != id) {
            self.release(&slot, "pour l'heure fixe")?;
        }
        slot.drop_overlay()?; // la voix est re-preparee ci-dessous, decalee du point de reprise
        slot.clear_duck(false)?;
        let item = target.with(|e| player_item(e, elapsed));
        let at = duration(elapsed);
        slot.write(|s| {
            s.entry = Some(target.clone());
            s.cut_requested = false;
            s.segue_missed = false;
            s.start_offset = elapsed;
            s.restart_start = false;
            s.resume_gap = if joined { elapsed } else { TimeSpan::ZERO };
            s.resume_note = joined.then(|| format!("repris à {at} après redémarrage (début pendant l'arrêt)"));
        });
        target.update(|e| {
            e.status = EntryStatus::Loaded;
            e.note = Some(if joined {
                format!("reprise à {at} (début pendant l'arrêt)")
            } else if elapsed > TimeSpan::ZERO {
                format!("reprise à {}", mm_ss(elapsed))
            } else {
                "reprise".to_owned()
            });
        });
        slot.player.load(item)?;
        self.prepare_overlay(brain, &slot, &target)?; // voix posee plus loin que le point de reprise : elle passe ; deja depassee : incident, l'element passe sans elle
        self.start_slot(&slot, if joined { self.options.restart_fade } else { fade_in })?;
        tracing::info!("Reprise d'antenne sur {target} a +{at}");
        let message = format!("Reprise d'antenne sur « {title} » à +{}{passed_text}", mm_ss(elapsed));
        self.raise_incident("reprise", message, Some(id));
        Ok(())
    }

    /// Le secours saute en 0 s ce qu'il ne peut pas jouer : des extraits a venir (il n'a pas de rendu), un fichier absent (verifie comme le moteur). Dans la suite continuee, une
    /// telle ligne qui tombe avant maintenant ne prend donc aucun temps : passee (« pas diffusé »), et la projection est refaite sans elle. Un fichier present mais illisible reste
    /// imprevisible (le secours le saute a l'ouverture, apres un instant) : limite connue.
    fn pass_what_the_secours_skips(&self, list: &mut [EntryRef], origin: DateTime, now: DateTime, passed: &mut Vec<Passed>) {
        let options = self.backtiming_options();
        let mut files: HashMap<i64, bool> = HashMap::new();
        let mut skipped = |e: &PlaylistEntry| {
            if e.is_hook_placeholder() {
                return Some("pas diffusé, extraits à venir non rendus");
            }
            if !self.options.check_files_exist || e.is_stream() {
                return None;
            }
            let exists = *files.entry(e.id).or_insert_with(|| Path::new(&e.file_path).is_file());
            (!exists).then_some("pas diffusé, fichier manquant")
        };
        for _ in 0..=list.len() {
            backtiming::compute(list, origin, None, &options);
            let silent = list.iter().find_map(|entry| {
                entry.with(|e| {
                    let at = e.scheduled_at_utc.filter(|s| e.is_pending() && !e.is_command() && *s < now)?;
                    Some((entry, at, skipped(e)?))
                })
            });
            let Some((entry, at, detail)) = silent else { return };
            pass(passed, entry, at, Some(detail), now);
        }
    }

    /// Lignes encore « a l'antenne » dans la playlist rechargee (statut Playing sans player : le processus precedent s'est arrete, proprement ou non, pendant qu'elles jouaient),
    /// traitees a la premiere prise d'antenne :
    ///  - la plus recente (pendant un enchainement, celle qui entrait) reprend a cue-in + (maintenant - ancre), avec un fondu court, si aucune heure fixe n'est tombee pendant
    ///    l'arret, s'il reste au moins `restart_minimum` avant son segue et avant la prochaine heure fixe, et si son fichier est la. Son depart d'origine est garde (une seule ligne
    ///    d'as-run, meme cle), la duree jouee ne compte pas le trou ;
    ///  - les autres (et elle si elle ne reprend pas) sont terminees « interrompu (redémarrage) », avec un evenement Interrupted (as-run) ;
    ///  - une ligne dont le depart n'avait jamais ete confirme par le thread audio redevient en attente (rien n'etait sorti).
    ///
    /// Seule la ligne a l'antenne est reprise : les lignes deja passees le restent, et sans reprise la regle habituelle (heure fixe due, lignes depassees, heure fixe a venir jamais
    /// en avance) decide de la suite.
    pub fn resume_interrupted(
        self: &Arc<Self>,
        brain: &mut Brain,
        last_alive_utc: Option<DateTime>,
        schedule_continued: bool,
    ) -> Result<Restart, AudioError> {
        let now = self.clock.utc_now();
        let slots = self.slots();
        let held = |id| slots.iter().any(|s| s.started() && s.holds(id));
        let is_orphan = |e: &&EntryRef| e.status() == EntryStatus::Playing && !held(e.id());
        let orphans: Vec<EntryRef> = self.playlist.with(|list| list.iter().filter(is_orphan).cloned().collect());
        if orphans.is_empty() {
            return Ok(Restart::NotResumed(None));
        }

        let candidate = orphans.iter().rfind(|e| e.started_at_utc().is_some());
        let mut candidate = candidate.map(|entry| {
            let anchor = entry.with(|e| anchor_of(e, now)).unwrap_or(now);
            let elapsed = now.since(anchor).max(TimeSpan::ZERO);
            Interrupted {
                entry: entry.clone(),
                elapsed,
                gap: entry
                    .with(|e| stop_of(e, last_alive_utc, now))
                    .map(|stop| now.since(stop).min(elapsed)),
                refusal: self.why_not_resume(entry, anchor, now),
            }
        });
        // Player de la reprise : libre, sinon un player precharge libere (son element redevient en attente). Aucun ne joue au demarrage.
        let mut slot = None;
        if let Some(c) = candidate.as_mut().filter(|c| c.refusal.is_none()) {
            slot = match self.acquire_slot(brain, &c.entry, false)? {
                Some(slot) => Some(slot),
                None => slots.iter().find(|s| !s.started()).cloned(),
            };
            if slot.is_none() {
                c.refusal = Some("aucun player libre".to_owned());
            }
        }

        let interrupted = self.playlist.mutate(|_| {
            let mut interrupted = Vec::new();
            for entry in &orphans {
                let refusal = match candidate.as_ref().filter(|c| c.entry.same(entry)) {
                    Some(c) if c.refusal.is_none() => continue,
                    Some(c) => c.refusal.as_deref(),
                    None => None,
                };
                interrupted.extend(entry.update(|e| end_interrupted(e, refusal, last_alive_utc, now)));
            }
            interrupted
        });
        for (entry, end, played) in interrupted {
            tracing::info!("Redemarrage : {entry} interrompu a l'arret ({} diffuse)", duration(played));
            self.entry_event.raise(&super::events::EntryEvent {
                kind: EntryEventKind::Interrupted,
                note: entry.note.clone(),
                entry,
                at_utc: end,
                played,
            });
        }
        let Some(candidate) = candidate else {
            return Ok(Restart::NotResumed(None));
        };
        let entry = &candidate.entry;
        let (id, title) = entry.with(|e| (e.id, e.title.clone()));
        let (Some(slot), None) = (slot, &candidate.refusal) else {
            let segue_at = entry.with(|e| anchor_of(e, now).map(|a| a.plus(e.air_length())));
            let then = if schedule_continued {
                "la suite reprend là où elle en est (flux de secours)"
            } else {
                "l'antenne reprend à l'heure courante"
            };
            let message = format!(
                "Redémarrage : « {title} » non repris ({}) ; {then}",
                candidate.refusal.unwrap_or_default()
            );
            self.raise_incident("reprise", message, Some(id));
            return Ok(Restart::NotResumed(segue_at));
        };

        if slot.entry_id().is_some() {
            self.release(&slot, "pour la reprise apres redemarrage")?;
        }
        slot.drop_overlay()?;
        slot.clear_duck(false)?;
        let elapsed = candidate.elapsed;
        let stopped = candidate
            .gap
            .map_or("durée d'arrêt inconnue".to_owned(), |gap| format!("arrêt de {}", downtime(gap)));
        let item = entry.with(|e| player_item(e, elapsed));
        // Trou de l'arret, plus le debut joue avant le depart reel de ce serveur (ligne rejointe au milieu apres un premier arret : ce debut etait sur le secours).
        let not_ours = entry.with(|e| {
            let from_anchor = e
                .started_at_utc
                .zip(anchor_of(e, now))
                .map(|(started, anchor)| started.since(anchor));
            from_anchor.unwrap_or(TimeSpan::ZERO).max(TimeSpan::ZERO)
        });
        let lost = candidate.gap.unwrap_or(TimeSpan::ZERO) + not_ours;
        slot.write(|s| {
            s.entry = Some(entry.clone());
            s.cut_requested = false;
            s.segue_missed = false;
            s.start_offset = elapsed;
            s.restart_start = true;
            s.resume_gap = lost.min(elapsed);
            s.resume_note = Some(format!("repris après redémarrage ({stopped})"));
        });
        let at = duration(elapsed);
        self.playlist
            .mutate(|_| entry.set_note(format!("reprise après redémarrage à {at} ({stopped})")));
        slot.player.set_gain(1.0)?;
        slot.player.load(item)?;
        self.prepare_overlay(brain, &slot, entry)?; // voix posee plus loin que le point de reprise : elle passe ; deja depassee : incident
        self.start_slot(&slot, self.options.restart_fade)?;
        let message = format!("Reprise après redémarrage : « {title} » à {at} ({stopped})");
        tracing::info!("{message}");
        self.raise_incident("reprise", message, Some(id));
        Ok(Restart::Resumed)
    }

    /// Raison de ne pas reprendre la ligne interrompue (phrase du journal), ou `None` si elle reprend.
    fn why_not_resume(&self, entry: &EntryRef, anchor: DateTime, now: DateTime) -> Option<String> {
        // Une heure fixe tombee pendant l'arret fait foi (regle des restes) : la ligne qui jouait avant elle n'a plus lieu d'etre.
        let due = self.playlist.with(|list| list.iter().rfind(|e| self.is_due_hard(e, now)).cloned());
        if let Some(due) = due {
            return Some(format!("heure fixe {} passée pendant l'arrêt", self.hm(due.fixed_time_utc())));
        }
        if entry.is_command() || entry.is_hook_placeholder() {
            return Some("élément sans fichier à reprendre".to_owned());
        }
        let minimum = self.options.restart_minimum;
        let segue_at = anchor.plus(entry.air_length());
        let gate = self.playlist.with(|list| list.iter().find(|e| e.with(is_hard_gate)).cloned());
        if let Some(gate) = gate
            && gate
                .hard_start_utc()
                .is_some_and(|hard| hard < segue_at && hard.since(now) < minimum)
        {
            return Some(format!("heure fixe {} imminente", self.hm(gate.fixed_time_utc())));
        }
        if segue_at <= now {
            return Some("fini pendant l'arrêt".to_owned());
        }
        if segue_at.since(now) < minimum {
            return Some(format!("fin trop proche, reste {}", duration(segue_at.since(now))));
        }
        self.file_is_missing(entry)
            .then(|| format!("fichier introuvable : {}", entry.file_path()))
    }
}

/// Termine une ligne qui ne reprend pas : ce qu'elle a diffuse, pour l'as-run. `None` : son depart n'avait jamais ete confirme, elle redevient en attente.
fn end_interrupted(
    e: &mut PlaylistEntry,
    refusal: Option<&str>,
    last_alive_utc: Option<DateTime>,
    now: DateTime,
) -> Option<(PlaylistEntry, DateTime, TimeSpan)> {
    let (Some(started), Some(anchor)) = (e.started_at_utc, anchor_of(e, now)) else {
        e.status = EntryStatus::Queued;
        e.air_anchor_utc = None;
        e.air_stopped_at_utc = None;
        return None;
    };
    let natural = anchor.plus(e.full_length()); // fin du fichier : la ligne n'a pas pu jouer au-dela
    let end = stop_of(e, last_alive_utc, now).unwrap_or(now).min(natural).max(started);
    let mut note = "interrompu (redémarrage)".to_owned();
    if let Some(refusal) = refusal {
        note = format!("{note} : {refusal}");
    }
    if len(&note) > 256 {
        note = truncate(&note, 256).to_owned();
    }
    e.status = EntryStatus::Played;
    e.ended_at_utc = Some(end);
    e.note = Some(note);
    // Ce que ce serveur a diffuse : depuis son depart reel, pas depuis l'ancre (une ligne rejointe au milieu apres un arret a commence sur le secours).
    let played = end.since(started.max(anchor)).max(TimeSpan::ZERO);
    Some((e.clone(), end, played))
}

/// Ancre de position d'une ligne interrompue : celle tenue a jour par le moteur, sinon le depart (ligne ecrite par une version qui ne tenait pas d'ancre : reprise au temps ecoule
/// depuis le depart). Une ancre incoherente (apres maintenant, ou avant le depart de plus que la duree de la ligne) retombe aussi sur le depart.
fn anchor_of(e: &PlaylistEntry, now: DateTime) -> Option<DateTime> {
    let started = e.started_at_utc?;
    let second = TimeSpan::from_secs(1);
    let sound = |a: &DateTime| *a <= now.plus(second) && *a >= started.minus(e.full_length()).minus(second);
    Some(e.air_anchor_utc.filter(sound).unwrap_or(started))
}

/// Instant de l'arret : arret propre note par le moteur, sinon dernier signe de vie du processus (bail du verrou) ; le plus recent des deux.
fn stop_of(e: &PlaylistEntry, last_alive_utc: Option<DateTime>, now: DateTime) -> Option<DateTime> {
    let stop = e.air_stopped_at_utc.max(last_alive_utc)?.min(now);
    Some(e.started_at_utc.map_or(stop, |started| stop.max(started)))
}

/// Duree d'arret lisible : « 6 s » sous la minute, sinon « 4:47 ».
fn downtime(d: TimeSpan) -> String {
    if d < TimeSpan::from_secs(60) {
        format!("{} s", d.total_seconds().max(0.0).round_ties_even())
    } else {
        duration(d)
    }
}

/// Type d'une ligne en clair, pour les traces de reprise.
fn kind_label(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Music => "musique",
        ItemKind::Jingle => "jingle",
        ItemKind::Id => "identifiant",
        ItemKind::Sweeper => "virgule sonore",
        ItemKind::Ad => "publicité",
        ItemKind::News => "info",
        ItemKind::Voicetrack => "voice track",
        ItemKind::Bed => "tapis",
        ItemKind::Hook => "extraits à venir",
        ItemKind::Stream => "flux",
        ItemKind::Command => "commande",
        _ => "élément",
    }
}

fn who(e: &PlaylistEntry) -> String {
    if is_blank(Some(&e.artist)) {
        e.title.clone()
    } else {
        format!("{} – {}", e.artist, e.title)
    }
}

/// « (passés pendant l'arrêt : « B », « C ») » pour l'incident de reprise ; cinq titres au plus, puis le compte.
fn passed_during_stop(titles: &[&str]) -> String {
    if titles.is_empty() {
        return String::new();
    }
    let list: Vec<String> = titles.iter().take(5).map(|t| format!("« {t} »")).collect();
    let more = if titles.len() > 5 {
        format!(" et {} autre(s)", titles.len() - 5)
    } else {
        String::new()
    };
    let word = if titles.len() == 1 { "passé" } else { "passés" };
    format!(" ({word} pendant l'arrêt : {}{more})", list.join(", "))
}
