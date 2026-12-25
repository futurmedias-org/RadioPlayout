//! Porte de `LogGenerator.cs`.

mod context;
mod fill;
mod hour_timing;
mod planned_entry;

use std::collections::HashMap;
use std::sync::Arc;

use radio_automation::{EntryTiming, PlaylistEntry, air_time};
use radio_contracts::{
    ClockSlotKind, ConflictSeverity, CuePointsDto, DateTime, ItemKind, LogListDto, ScheduleConflictDto, ScheduleConflictKind,
    clock_conditions, schedule_conflict_text, text, voice_slot_rules, voice_track_conventions,
};
use radio_server_data::{Clock, ClockSlot, MusicTemplate, MusicTemplateSlot, PickSource};

pub use self::context::{CampaignBooking, EntryTest, GenerationContext, HourPlan, IntegratedScreen, ResumePoint, Templates};
use self::fill::SourceStats;
pub use self::fill::{FILL_EARLY_MS, FILL_LATE_MS, FIT_OLDEST_SHARE, IMAGING_MAX_MS, STAND_IN_NOTE, is_imaging_item};
pub use self::hour_timing::{HOUR_MS, HourTiming};
pub use self::planned_entry::{PlannedEntry, VoiceSlotRevision, row_cues};
use super::catalog::Candidate;
use super::dotnet::{self, invariant_day_hm};
use super::rotation_selector::{MAX_RELAX_LEVEL, PickOutcome, PickRequest, RotationSelector, capitalize, day_at, join_fr};
use super::scheduling_mapping::clock_slot_dto;
use super::screen_reservation::{ScreenBreak, ScreenHour, ScreenPlacement, screen_timeline};

/// Duree nominale d'un hook pour le backtiming avant rendu (la duree reelle remplace celle-ci au prechargement).
pub const HOOK_NOMINAL_MS: i32 = 8000;

/// Generateur de log : deroule les creneaux d'une horloge (choix, elements fixes, modeles, reperes, remplissage) et produit les lignes de l'heure avec leurs heures
/// projetees et un rapport de conflits explicite. Pur : aucune base, aucune E/S. Deterministe a graine egale. L'element precedent est conserve d'une heure a l'autre
/// (flux d'energie). Chaque conflit est ecrit pour un operateur : une phrase en heure locale, un conseil, le detail technique a part.
pub struct LogGenerator {
    pub ctx: GenerationContext,
    /// Dernier element place, tous types confondus (jamais deux fois le meme de suite). Peut etre initialise depuis l'historique.
    pub previous: Option<Arc<Candidate>>,
    /// Dernier titre musical place : porte le flux d'energie d'une heure a l'autre, meme a travers l'habillage.
    pub previous_music: Option<Arc<Candidate>>,
}

/// Une heure a generer ([`LogGenerator::generate_hour`]).
#[derive(Default)]
pub struct HourRequest<'a> {
    pub hour_start_utc: DateTime,
    /// `None` : la grille n'a pas d'horloge.
    pub clock: Option<Arc<Clock>>,
    /// Sequence musicale affectee par la grille ; les creneaux Template / Fill qui n'ont pas de sequence propre l'utilisent, bloc par bloc (l'horloge donne la
    /// structure, la sequence la couleur).
    pub grid_template: Option<Arc<MusicTemplate>>,
    /// Liste generee (les creneaux AdBreak prennent les reservations de cet ecran).
    pub log_list_id: i32,
    /// Duree cible d'un ecran (remplissage et conflits de duree), `None` = l'heure entiere.
    pub target_ms: Option<i32>,
    /// Liste principale (complement ADR-0011 du 2026-09-30) : ecrans que leurs evenements inseront dans l'heure ; chacun prend sa place entre deux lignes comme
    /// l'action InsertList le placera, le remplissage de fin d'heure les reserve tous, un repere ceux qui passeront avant lui ; la duree de l'heure les compte :
    /// 60:00 au total, a −5 s / +10 s.
    pub screens: &'a [ScreenBreak],
    /// Complement ADR-0011 du 2026-11-08, « Régénérer la suite » : seule la suite de l'heure a partir de [`ResumePoint::at_ms`] est produite, calee sur
    /// l'horloge ; les ecrans inseres par evenement avant ce point sont passes, plus reserves.
    pub resume: Option<ResumePoint<'a>>,
}

/// Une heure en cours de construction.
struct Build<'a> {
    plan: HourPlan,
    /// Instant de l'heure, ecrans places compris.
    t: i64,
    /// Repere en attente du prochain element.
    pending: Option<SlotTiming>,
    counts: HashMap<i32, i32>,
    target_ms: i32,
    log_list_id: i32,
    /// Ecrans de l'heure (liste principale) pas encore places : chacun prend sa place entre deux lignes au fil de la generation, avec la regle de la projection
    /// ([`HourTiming::apply`]).
    screens: Vec<ScreenBreak>,
    /// Depart et fin de la derniere ligne placee (hors ecrans) : ou tombe l'instant de tir d'un ecran.
    main_start: i64,
    main_end: i64,
    /// Temps d'antenne des sources pendant l'heure generee (cache).
    sources: Vec<SourceStats>,
    /// Position du creneau dont l'heure fixe / souple a deja ete donnee a son premier element : un creneau qui produit plusieurs elements (ecran pub, bloc de
    /// sequence, remplissage, ecran recopie) ne donne son heure qu'au premier, les suivants enchainent.
    timed_slot_done: Option<i32>,
    /// Ecrans (listes) que les creneaux Ecran de l'horloge integreront dans cette heure : heure generee, non vide, pas deja inseree.
    integrable: HashMap<i32, Arc<ScreenHour>>,
    /// Reprise d'une heure deja a l'antenne ; `None` pour une heure entiere.
    resume: Option<ResumePoint<'a>>,
    /// Reprise : la premiere ligne de la suite est placee, les suivantes passent normalement.
    resumed: bool,
    /// Reprise bornee ([`ResumePoint::until_ms`]) : l'arret est atteint, plus rien n'est place.
    stopped: bool,
}

/// Heure fixe ou souple a donner au prochain element, depuis le debut de l'heure.
#[derive(Debug, Clone, Copy)]
struct SlotTiming {
    timing: EntryTiming,
    offset_ms: i32,
}

/// Ce que le jugement d'un creneau Condition donne a deroule (complement ADR-0011 du 2026-11-11).
#[derive(Default)]
struct JudgedSlot {
    /// Le cas retenu, en mots, pour le detail des conflits que son contenu ecrit.
    case_note: Option<String>,
    /// Creneau que rien ne permet de derouler (aucun cas, aucun cas qui corresponde, contenu illisible) : phrase, conseil, detail.
    broken: Option<(String, &'static str, String)>,
}

impl Build<'_> {
    /// Place les ecrans dus avant la ligne suivante (regle d'InsertList, comme la projection) : `t` avance d'autant.
    fn place_due_screens(&mut self) {
        if self.plan.entries.is_empty() {
            return;
        }
        let (main_start, main_end) = (self.main_start, self.main_end);
        let t = &mut self.t;
        self.screens.retain(|s| {
            let offset = i64::from(s.offset_ms);
            if offset
                >= if s.placement == ScreenPlacement::AfterNext {
                    main_start
                } else {
                    main_end
                }
            {
                return true;
            }
            let from = if s.placement == ScreenPlacement::AtTime {
                (*t).min(offset).max(main_start)
            } else {
                *t
            };
            *t = from + i64::from(s.length_ms);
            false
        });
    }

    /// Temps que les ecrans pas encore places occuperont avant la cible d'un remplissage si la prochaine ligne part a `start` : fin de l'heure = tous (ils passent
    /// avant le top) ; repere ou « jusqu'à » = ceux partis avant cette ligne (ils passent juste apres elle, donc avant le repere) et ceux a heure fixe avant la
    /// cible. Un ecran qui part pendant la derniere ligne du remplissage passe apres le repere : il n'est pas compte (sinon l'heure attendrait le repere en
    /// silence).
    fn screens_before(&self, start: i64, target: i64, end_of_hour: bool) -> i64 {
        let before = |s: &&ScreenBreak| {
            let limit = if s.placement == ScreenPlacement::AtTime { target } else { start };
            end_of_hour || i64::from(s.offset_ms) < limit
        };
        self.screens.iter().filter(before).map(|s| i64::from(s.length_ms)).sum()
    }

    fn conflict(
        &mut self,
        kind: ScheduleConflictKind,
        severity: ConflictSeverity,
        message: String,
        advice: impl Into<String>,
        detail: String,
    ) {
        self.plan.conflicts.push(ScheduleConflictDto {
            kind,
            severity,
            hour_start_utc: self.plan.hour_start_utc,
            position: Some(self.plan.entries.len() as i32),
            message,
            advice: Some(advice.into()),
            detail: Some(detail),
        });
    }

    fn clock_code(&self) -> &str {
        self.plan.clock.as_ref().map_or("", |c| &c.code)
    }

    /// Reprise (complement ADR-0011 du 2026-11-08) : la ligne qui part a `start` entre-t-elle dans la suite ? Avant le point de reprise, l'horloge se deroule a
    /// blanc : la ligne est du passe, elle n'est pas placee et ne laisse aucune trace (ni historique, ni compteur, ni conflit) ; celle qui chevauche le point de
    /// reprise s'y arrete (la suite part au point de reprise, le remplissage en cours vise toujours sa cible). Une ligne que l'appelant doit garder
    /// ([`ResumePoint::must_keep`] : ecran pub ou spot pas encore diffuse) n'est jamais du passe : elle ouvre la suite, sans son heure fixe (deja passee). Un spot
    /// ou une info deja la ([`ResumePoint::already_there`]) n'est jamais place une seconde fois. Reprise bornee ([`ResumePoint::until_ms`]) : une ligne qui
    /// partirait a l'arret ou apres, ou le deborderait de plus de [`ResumePoint::STOP_LATE_MS`], n'est pas placee et la generation s'arrete. Hors reprise,
    /// toujours vrai.
    fn admit(&mut self, e: &mut PlannedEntry, start: &mut i64, air_ms: i64) -> bool {
        let Some(resume) = &mut self.resume else { return true };
        if self.stopped {
            return false;
        }
        let at_ms = i64::from(resume.at_ms);
        if !self.resumed && *start < at_ms {
            if !resume.must_keep.as_mut().is_some_and(|keep| keep(e)) {
                self.t = (*start + air_ms).min(at_ms);
                return false;
            }
            *start = at_ms;
            e.timing = EntryTiming::Normal;
            e.fixed_time_utc = None;
        } else if resume.already_there.as_mut().is_some_and(|there| there(e)) {
            return false; // deja diffuse ou garde ailleurs dans l'heure : jamais deux fois, sans prendre de temps
        }
        self.resumed = true;
        // Suite bornee : rien qui parte a l'arret ou apres, rien qui le deborde de plus de STOP_LATE_MS ; la generation s'arrete la.
        if let Some(until) = resume.until_ms.map(i64::from)
            && (*start >= until || *start + air_ms > until + i64::from(ResumePoint::STOP_LATE_MS))
        {
            self.stopped = true;
            return false;
        }
        true
    }

    /// Donne a une ligne l'heure de son creneau et son depart, puis demande a la reprise si elle entre. Vrai : `t` est a son depart.
    ///
    /// Heure du creneau pour son premier element seulement : trois spots d'un ecran a 15:00 partent a 15:00, 15:30, 16:00, pas tous a 15:00 (chacun coupait le
    /// precedent), un remplissage ou un bloc de sequence a heure fixe enchaine apres son premier titre.
    fn open_line(&mut self, e: &mut PlannedEntry, slot: &ClockSlot, air_ms: i64) -> bool {
        self.place_due_screens(); // ecrans partis avant cette ligne : ils passent avant elle (regle d'InsertList)
        let mut start = self.t;
        if let Some(tm) = slot_timing(self, slot).filter(|tm| tm.timing != EntryTiming::Normal) {
            e.timing = tm.timing;
            e.fixed_time_utc = Some(self.plan.hour_start_utc.add_ms(tm.offset_ms.into()));
            start = air_time::next_start_at_ms(self.t, 0, tm.timing, Some(tm.offset_ms.into()));
        }
        self.pending = None;
        if slot.timing != 0 {
            self.timed_slot_done = Some(slot.position);
        }
        if !self.admit(e, &mut start, air_ms) {
            return false;
        }
        self.t = start;
        true
    }

    /// Ajoute la ligne a l'instant `t`, qui avance de son temps d'antenne.
    fn push_line(&mut self, mut e: PlannedEntry) {
        e.scheduled_at_utc = self.plan.hour_start_utc.add_ms(self.t);
        self.main_start = self.t;
        self.t += i64::from(e.air_length_ms);
        self.main_end = self.t;
        self.plan.entries.push(e);
    }
}

impl LogGenerator {
    pub fn new(ctx: GenerationContext) -> Self {
        LogGenerator {
            ctx,
            previous: None,
            previous_music: None,
        }
    }

    /// Genere une heure.
    pub fn generate_hour(&mut self, request: HourRequest) -> HourPlan {
        let HourRequest {
            hour_start_utc,
            clock,
            grid_template,
            log_list_id,
            target_ms,
            screens,
            resume,
        } = request;
        let target = target_ms.filter(|t| *t > 0).unwrap_or(HOUR_MS);
        let mut reserved = if log_list_id == 0 && target == HOUR_MS {
            screen_timeline::normalize(screens)
        } else {
            Vec::new()
        };
        // Reprise : avant un arret, aucun ecran reserve (l'arret, projection de la playlist, ne les compte pas encore). Sinon, ceux que leur evenement inserera
        // encore : tir a partir de maintenant ; un tir avant la reprise (pendant ce qui joue ou est garde devant la suite) prend sa place a la reprise. Les ecrans
        // deja tires (avant maintenant) sont dans la playlist ou passes.
        if let Some(resume) = &resume {
            let from = resume.now_ms.unwrap_or(resume.at_ms).min(resume.at_ms);
            reserved.retain(|s| resume.until_ms.is_none() && s.offset_ms >= from);
            for s in reserved.iter_mut().filter(|s| s.offset_ms < resume.at_ms) {
                s.offset_ms = resume.at_ms;
                s.placement = ScreenPlacement::AfterCurrent;
            }
        }
        // Ecrans dans l'heure (complement ADR-0011 du 2026-09-30) : un ecran que l'horloge integre par un creneau Ecran a ses lignes dans l'heure ; il n'est plus
        // reserve (son evenement ne l'insere pas une seconde fois). Les autres gardent leur reservation.
        let mut integrable = HashMap::new();
        for s in clock.iter().filter(|_| log_list_id == 0).flat_map(|c| &c.slots) {
            if let Some(id) = s.log_list_id.filter(|id| s.kind == ClockSlotKind::ListInsert && *id > 0)
                && let Some(screen) = self.ctx.screen_hours.get(&(id, hour_start_utc))
                && !screen.entries.is_empty()
                && screen.state != 1
            {
                integrable.insert(screen.list_id, screen.clone());
            }
        }
        reserved.retain(|s| !integrable.contains_key(&s.log_list_id));
        let mut plan = HourPlan {
            hour_start_utc,
            clock: clock.clone(),
            music_template: grid_template.clone(),
            slots: Vec::new(),
            entries: Vec::new(),
            conflicts: Vec::new(),
            planned_ms: 0,
            delta_ms: 0,
            screens: reserved.clone(),
            integrated: Vec::new(),
        };
        let Some(clock) = clock else {
            let local = self.local(hour_start_utc);
            plan.conflicts.push(ScheduleConflictDto {
                kind: ScheduleConflictKind::NoClock,
                severity: ConflictSeverity::Error,
                hour_start_utc,
                position: None,
                message: format!("La grille n'a pas d'horloge pour {} : rien ne peut être programmé.", day_hour(local)),
                advice: Some(
                    if log_list_id == 0 {
                        "Affectez une horloge à cette case dans l'onglet GRILLE (ou posez une exception de date)."
                    } else {
                        "Affectez une horloge à cette case dans l'onglet GRILLE, liste de l'écran sélectionnée (ou posez une exception de date)."
                    }
                    .to_owned(),
                ),
                detail: Some(format!("{} (heure locale) · liste {log_list_id}", invariant_day_hm(local))),
            });
            plan.delta_ms = -target;
            return plan;
        };
        let mut b = Build {
            plan,
            t: 0,
            pending: None,
            // Reprise : ce qui est deja passe de l'heure compte dans le plafond par categorie (MaxPerHour).
            counts: resume.as_ref().map(|r| r.counts.clone()).unwrap_or_default(),
            target_ms: target,
            log_list_id,
            screens: reserved.clone(),
            main_start: 0,
            main_end: 0,
            sources: Vec::new(),
            timed_slot_done: None,
            integrable,
            resume,
            resumed: false,
            stopped: false,
        };
        let mut slots = clock.slots.clone();
        slots.sort_by_key(|s| s.position);
        // Creneaux Condition (complement ADR-0011 du 2026-11-11) : juges une fois, ici, avant de derouler l'heure. Celui dont le cas a un contenu devient l'element
        // fixe ou le titre tire de ce cas ; tout ce qui suit (cible et reserve d'un remplissage, heures fixes, reprise) lit cette liste. Une horloge sans condition
        // garde sa liste telle quelle : son deroule ne change pas.
        let judged = if slots.iter().any(|s| s.kind == ClockSlotKind::Condition) {
            self.resolve_conditions(&b, &mut slots)
        } else {
            Vec::new()
        };
        for i in 0..slots.len() {
            if b.stopped {
                break;
            }
            let slot = &slots[i];
            let written = b.plan.conflicts.len();
            let judged = judged.get(i);
            match slot.kind {
                ClockSlotKind::Marker => {
                    let timing = EntryTiming::from_value(if slot.timing == 0 { 1 } else { slot.timing });
                    b.pending = Some(SlotTiming {
                        timing,
                        offset_ms: slot.offset_ms,
                    });
                }
                ClockSlotKind::Item => self.place_fixed_item(&mut b, slot),
                ClockSlotKind::Pick => self.pick_and_place(&mut b, &slot.source, slot, slot.label.as_deref()),
                ClockSlotKind::Template => {
                    if let Some(template) = self.resolve_template(&mut b, slot, grid_template.as_ref()) {
                        for ts in block_slots(&template, slot.block) {
                            if b.stopped {
                                break;
                            }
                            self.pick_and_place(&mut b, &ts.source, slot, ts.label.as_deref().or(slot.label.as_deref()));
                        }
                    }
                }
                ClockSlotKind::Fill => self.fill(&mut b, &slots, i, grid_template.as_ref()),
                ClockSlotKind::AdBreak => self.place_ad_break(&mut b, slot),
                ClockSlotKind::AutoHook => place_hook(&mut b, slot),
                ClockSlotKind::ListInsert => self.place_screen(&mut b, slot),
                ClockSlotKind::VoiceTrack => place_voice_slot(&mut b, slot),
                // Reste une condition : son cas ne donne rien (aucune ligne, aucune heure posee, rien a dire : comme un ecran pub sans campagne, le creneau a heure
                // dite reste la cible du remplissage d'avant), ou elle est abimee, et c'est ecrit en erreur, jamais muet.
                ClockSlotKind::Condition => {
                    if let Some((message, advice, detail)) = judged.and_then(|j| j.broken.clone()) {
                        b.conflict(
                            ScheduleConflictKind::ItemUnavailable,
                            ConflictSeverity::Error,
                            message,
                            advice,
                            detail,
                        );
                    }
                }
                ClockSlotKind::Unknown(_) => {}
            }
            // Conflits ecrits par le contenu d'un cas (element indisponible, source vide, regle assouplie…) : le detail dit de quel cas ils viennent.
            if let Some(note) = judged.and_then(|j| j.case_note.as_deref()) {
                for c in &mut b.plan.conflicts[written..] {
                    c.detail = Some(match c.detail.as_deref() {
                        None | Some("") => note.to_owned(),
                        Some(detail) => format!("{detail} · {note}"),
                    });
                }
            }
        }
        let timing = HourTiming {
            hour_start_utc,
            tolerance: self.ctx.tolerance(),
            target_ms: target,
            tz: self.ctx.time_zone,
            screens: &reserved,
            start_ms: b.resume.as_ref().map_or(0, |r| r.at_ms.into()),
            measure_end: b.resume.as_ref().is_none_or(|r| r.until_ms.is_none()),
        };
        let mut plan = b.plan;
        plan.slots = slots;
        (plan.planned_ms, plan.delta_ms) = timing.apply(&mut plan.entries, &mut plan.conflicts);
        plan
    }

    /// Creneaux Condition (complement ADR-0011 du 2026-11-11) : chaque creneau est juge a sa position prevue dans l'horloge, en heure locale de la station, par la
    /// regle du contrat ([`clock_conditions::resolve`], celle que le poste applique aussi) : jamais la duree des elements, donc jamais le tirage. Le premier cas qui
    /// correspond gagne. Le creneau dont le cas a un contenu est remplace, dans `slots`, par un creneau Element fixe ou Titre tire qui garde son identifiant, sa
    /// place, son heure fixe ou souple, et prend le libelle du cas (a defaut le sien). Un cas « rien » laisse le creneau tel quel : il ne placera rien. Une
    /// condition qui ne peut pas se derouler (aucun cas en base, aucun cas qui corresponde, contenu illisible) reste aussi telle quelle : sa raison est gardee et
    /// ecrite en erreur a son tour dans l'heure, jamais un cas pris au hasard.
    fn resolve_conditions(&self, b: &Build, slots: &mut [ClockSlot]) -> Vec<JudgedSlot> {
        const ADVICE: &str = "Rouvrez ce créneau dans l'onglet HORLOGES et enregistrez ses cas (au moins « Sinon »).";
        let code = b.clock_code();
        let broken = |message, advice, detail| JudgedSlot {
            broken: Some((message, advice, detail)),
            ..JudgedSlot::default()
        };
        if b.log_list_id != LogListDto::MAIN_ID {
            // Horloge d'un ecran : l'heure de l'ecran passe a la minute d'insertion de sa liste, pas a son debut ; le jugement serait faux. Refusee a
            // l'enregistrement (clock_conditions::list_problem) ; une base qui en contient deja une ne joue rien pour ce creneau et le dit en erreur, jamais un cas
            // juge au debut de l'heure.
            let refuse = |slot: &ClockSlot| {
                if slot.kind != ClockSlotKind::Condition {
                    return JudgedSlot::default();
                }
                broken(
                    format!("{} Rien n'a été programmé pour ce créneau.", clock_conditions::MAIN_LIST_ONLY),
                    "Retirez ce créneau de l'horloge de l'écran dans l'onglet HORLOGES et posez la condition dans l'horloge de la liste principale.",
                    format!(
                        "créneau {} · horloge {code} · liste {} · condition hors de la liste principale",
                        slot.position + 1,
                        b.log_list_id
                    ),
                )
            };
            return slots.iter().map(refuse).collect();
        }
        let dtos: Vec<_> = slots.iter().map(clock_slot_dto).collect();
        let verdicts = clock_conditions::resolve(&dtos, b.plan.hour_start_utc, self.ctx.time_zone, b.target_ms);
        let mut judged = Vec::with_capacity(slots.len());
        for ((slot, dto), verdict) in slots.iter_mut().zip(&dtos).zip(verdicts) {
            let Some(verdict) = verdict else {
                judged.push(JudgedSlot::default());
                continue;
            };
            let name = capitalize(&slot_name(slot));
            let place = format!("créneau {} · horloge {code}", slot.position + 1);
            let at = format!(
                "jugée {} {} à {} (à {} de l'heure)",
                dotnet::short_day_name(verdict.local),
                dotnet::dm(verdict.local),
                dotnet::hms(verdict.local),
                clock_conditions::offset(verdict.offset_ms)
            );
            let mut cases: Vec<_> = slot.branches.iter().collect(); // l'ordre de clock_slot_dto : celui des index du jugement
            cases.sort_by_key(|c| c.position);
            let chosen = usize::try_from(verdict.branch).ok().and_then(|i| cases.get(i).copied()).cloned();
            judged.push(if cases.is_empty() {
                broken(
                    format!("{name} (condition) n'a aucun cas : rien n'a été programmé pour ce créneau."),
                    ADVICE,
                    format!("{place} · condition sans cas"),
                )
            } else if let Some(chosen) = chosen {
                let case = &dto.branches.as_ref().expect("cas du creneau")[verdict.branch as usize];
                let case_name = if clock_conditions::is_always(case) {
                    "cas « Sinon »".to_owned()
                } else {
                    format!("cas {} ({})", verdict.branch + 1, clock_conditions::describe_branch(case))
                };
                let label = if text::is_blank(chosen.label.as_deref()) { slot.label.clone() } else { chosen.label };
                let content = match chosen.kind {
                    None => None, // rien : le creneau reste une condition, qui ne place rien
                    Some(ClockSlotKind::Item) => Some((ClockSlotKind::Item, chosen.media_item_id, PickSource::default())),
                    Some(ClockSlotKind::Pick) if !chosen.source.is_empty() => Some((ClockSlotKind::Pick, None, chosen.source)),
                    Some(other) => {
                        // Titre tire sans source (il tirerait dans toute la mediatheque) ou contenu d'une nature inconnue ici : rien n'est place.
                        let content = if other == ClockSlotKind::Pick { "titre tiré sans source".to_owned() } else { other.to_string() };
                        judged.push(broken(
                            format!(
                                "Le {case_name} du{} (condition) n'a pas de contenu utilisable : rien n'a été programmé pour ce créneau.",
                                &slot_name(slot)[2..]
                            ),
                            "Rouvrez ce créneau dans l'onglet HORLOGES et choisissez le contenu de ce cas (élément fixe, titre tiré dans une catégorie, ou rien).",
                            format!("{place} · condition : {case_name}, {at} · contenu {content}"),
                        ));
                        continue;
                    }
                };
                match content {
                    None => JudgedSlot::default(),
                    Some((kind, media_item_id, source)) => {
                        *slot = ClockSlot {
                            id: slot.id,
                            clock_id: slot.clock_id,
                            position: slot.position,
                            kind,
                            label,
                            offset_ms: slot.offset_ms,
                            timing: slot.timing,
                            media_item_id,
                            source,
                            ..ClockSlot::default()
                        };
                        JudgedSlot {
                            case_note: Some(format!("condition : {case_name}, {at}")),
                            ..JudgedSlot::default()
                        }
                    }
                }
            } else {
                broken(
                    format!(
                        "{name} (condition) n'a plus de cas « Sinon » et aucun cas ne correspond {} : rien n'a été programmé pour ce créneau.",
                        day_at(verdict.local)
                    ),
                    ADVICE,
                    format!("{place} · condition : aucun cas retenu sur {}, {at}", cases.len()),
                )
            });
        }
        judged
    }

    /// Sequence d'un creneau : la sienne, sinon celle de la grille ; `None` (avec conflit ecrit) si aucune n'existe.
    fn resolve_template(&self, b: &mut Build, slot: &ClockSlot, grid_template: Option<&Arc<MusicTemplate>>) -> Option<Arc<MusicTemplate>> {
        let name = slot_name(slot);
        let position = slot.position + 1;
        if let Some(id) = slot.music_template_id {
            if let Some(own) = self.ctx.templates.get(&id) {
                return Some(own.clone());
            }
            b.conflict(
                ScheduleConflictKind::ItemUnavailable,
                ConflictSeverity::Error,
                format!("La séquence musicale n° {id} attendue par {name} n'existe plus : rien n'a été programmé pour ce créneau."),
                "Choisissez une autre séquence pour ce créneau dans l'onglet HORLOGES, ou recréez-la dans l'onglet SÉQUENCES.",
                format!("séquence n° {id} · créneau {position} · horloge {}", b.clock_code()),
            );
            return None;
        }
        if let Some(template) = grid_template {
            return Some(template.clone());
        }
        if slot.kind == ClockSlotKind::Fill && !slot.source.is_empty() {
            return None; // remplissage sur sa propre source : pas de sequence requise
        }
        b.conflict(
            ScheduleConflictKind::ItemUnavailable,
            ConflictSeverity::Error,
            format!(
                "{} attend une séquence musicale mais n'en a aucune : ni dans l'horloge, ni dans la case de grille.",
                capitalize(&name)
            ),
            "Affectez une séquence à la case de grille (onglet GRILLE) ou au créneau lui-même (onglet HORLOGES).",
            format!("créneau {position} · horloge {} · case de grille sans séquence", b.clock_code()),
        );
        None
    }

    /// Passages reserves pour cet ecran (liste), ce jour et cette heure locale, periode respectee, par priorite decroissante puis nom.
    fn bookings(&self, b: &Build) -> Vec<CampaignBooking> {
        let local = self.local(b.plan.hour_start_utc);
        let date = local.date();
        let mut bookings: Vec<CampaignBooking> = self
            .ctx
            .campaigns
            .iter()
            .filter(|k| {
                k.log_list_id == b.log_list_id
                    && k.day_of_week == local.day_of_week()
                    && k.hour == local.hour() as i32
                    && (k.start_date..=k.end_date).contains(&date)
            })
            .cloned()
            .collect();
        bookings.sort_by(|x, y| {
            let by_name = || text::cmp_ordinal(&text::upper(&x.name), &text::upper(&y.name));
            y.priority
                .cmp(&x.priority)
                .then_with(by_name)
                .then(x.campaign_id.cmp(&y.campaign_id))
        });
        bookings
    }

    /// Écran pub : les spots reserves par les campagnes pour cet ecran, ce jour et cette heure locale, par priorite decroissante (puis nom), chacun autant de fois
    /// que reserve ; `max_items` plafonne l'ecran et le surplus est ecrit dans le rapport, jamais perdu en silence.
    fn place_ad_break(&mut self, b: &mut Build, slot: &ClockSlot) {
        let local = self.local(b.plan.hour_start_utc);
        let list = b.log_list_id;
        let bookings = self.bookings(b);
        let what = slot.label.as_deref().unwrap_or("écran pub");
        if bookings.is_empty() {
            // Rien a placer : l'heure fixe ou souple du creneau ne passe a aucun autre element (jamais de repere orphelin qui couperait le titre en cours au milieu
            // de l'heure) ; le remplissage d'avant la garde seulement comme cible, le suivant enchaine.
            let (kind, severity) = (ScheduleConflictKind::EmptySource, ConflictSeverity::Info);
            let not_set = if slot.timing != 0 {
                let kind = if slot.timing == 1 { "fixe" } else { "souple" };
                format!(" · heure {kind} {} non posée", dotnet::fmt_ms(slot.offset_ms.into()))
            } else {
                String::new()
            };
            b.conflict(
                kind,
                severity,
                format!("L'écran « {what} » n'a aucune campagne réservée {} : il reste vide.", day_hour(local)),
                if list == 0 && slot.timing != 0 {
                    "Rien à faire si c'est voulu. Pour placer ici un écran pub séparé (ECRAN15, ECRAN45…), utilisez un créneau « Écran (liste séparée) » dans l'onglet HORLOGES.".to_owned()
                } else {
                    schedule_conflict_text::default_advice(kind, Some(severity))
                },
                format!("liste {list} · {} (heure locale) · réservations 0{not_set}", invariant_day_hm(local)),
            );
            return;
        }
        let max = slot.max_items.unwrap_or(i32::MAX);
        let mut placed = 0;
        let mut skipped: Vec<&str> = Vec::new();
        for k in &bookings {
            for _ in 0..k.count {
                if b.stopped {
                    return; // reprise bornee : l'ecran tombe apres l'arret, il est deja dans la playlist
                }
                if placed >= max {
                    if !skipped.contains(&k.name.as_str()) {
                        skipped.push(&k.name);
                    }
                    break;
                }
                let Some(c) = self.ctx.catalog.by_id(k.media_item_id).cloned() else {
                    b.conflict(
                        ScheduleConflictKind::ItemUnavailable,
                        ConflictSeverity::Error,
                        format!(
                            "Le spot de la campagne « {} » (élément n° {}) est introuvable, désactivé ou en doublon : il n'a pas été placé dans l'écran « {what} ».",
                            k.name, k.media_item_id
                        ),
                        "Rattachez un spot valide à la campagne dans l'onglet CAMPAGNES, ou réactivez l'élément dans la médiathèque.",
                        format!("campagne n° {} · élément n° {} · liste {list}", k.campaign_id, k.media_item_id),
                    );
                    break;
                };
                if c.is_missing {
                    b.conflict(
                        ScheduleConflictKind::MissingFile,
                        ConflictSeverity::Error,
                        format!(
                            "Le spot de la campagne « {} » ({}) est programmé mais son fichier est introuvable sur le serveur : il n'a pas été placé dans l'écran « {what} ».",
                            k.name, c.title
                        ),
                        "Rescannez la médiathèque, ou rattachez un autre spot à la campagne dans l'onglet CAMPAGNES.",
                        format!("campagne n° {} · élément n° {} · fichier {}", k.campaign_id, c.id, c.file_path),
                    );
                    break;
                }
                let label = format!("PUB · {}", k.name);
                self.place(b, &PickOutcome::imposed(c.clone()), &c, slot, Some(&label));
                placed += 1;
            }
        }
        if !skipped.is_empty() {
            let (kind, severity) = (ScheduleConflictKind::ScreenFull, ConflictSeverity::Warning);
            let (the, verb) = if skipped.len() == 1 {
                ("la réservation de ", "n'a pas été placée")
            } else {
                ("les réservations de ", "n'ont pas été placées")
            };
            b.conflict(
                kind,
                severity,
                format!(
                    "L'écran « {what} » est plein ({max} spot{} au maximum) : {the}{} {verb}.",
                    if max > 1 { "s" } else { "" },
                    join_fr(&skipped)
                ),
                schedule_conflict_text::default_advice(kind, Some(severity)),
                format!(
                    "plafond {max} · réservations {} · placés {placed} · liste {list}",
                    bookings.iter().map(|k| k.count).sum::<i32>()
                ),
            );
        }
    }

    /// Creneau « Écran (liste séparée) » (complement ADR-0011 du 2026-09-30, ecrans dans l'heure) : les lignes de l'heure de l'ecran, generee juste avant, sont
    /// recopiees ici, groupees sous le nom de la liste. La premiere prend l'heure du creneau (heure fixe : l'ecran part a son heure, ce qui joue est coupe ; sinon
    /// elle suit la ligne precedente, comme le conteneur de mAirList apres le bloc musical), les autres enchainent. Ecran non genere ou vide : rien n'est recopie,
    /// c'est ecrit, et aucune heure n'est posee (jamais de repere orphelin).
    fn place_screen(&self, b: &mut Build, slot: &ClockSlot) {
        let n = slot.position + 1;
        let local = self.local(b.plan.hour_start_utc);
        let unavailable = ScheduleConflictKind::ItemUnavailable;
        let Some(list_id) = slot.log_list_id.filter(|id| *id > 0) else {
            b.conflict(
                unavailable,
                ConflictSeverity::Error,
                format!("Le créneau Écran {n} de l'horloge n'a pas de liste : rien n'a été intégré."),
                "Choisissez la liste de l'écran (ECRAN15, ECRAN45…) pour ce créneau dans l'onglet HORLOGES.",
                format!("créneau {n} · horloge {} · liste absente", b.clock_code()),
            );
            return;
        };
        if b.log_list_id != 0 {
            b.conflict(
                unavailable,
                ConflictSeverity::Error,
                format!("Le créneau Écran {n} n'a de sens que dans une horloge de la liste principale : il a été ignoré."),
                "Retirez ce créneau de l'horloge de l'écran (onglet HORLOGES).",
                format!("créneau {n} · horloge {} · liste générée {}", b.clock_code(), b.log_list_id),
            );
            return;
        }
        let Some(screen) = b.integrable.get(&list_id).cloned() else {
            let known = self.ctx.screen_hours.get(&(list_id, b.plan.hour_start_utc));
            if known.is_some_and(|k| k.state == 1) {
                return; // deja insere a l'antenne par son evenement (heure passee) : rien a recopier, rien a dire
            }
            let name = known
                .map(|k| k.name.clone())
                .or_else(|| slot.label.clone())
                .unwrap_or_else(|| format!("liste n° {list_id}"));
            let code = known.map_or_else(|| list_id.to_string(), |k| k.code.clone());
            let kind = ScheduleConflictKind::ScreenMissing;
            let (severity, state, why) = if known.is_some() {
                (ConflictSeverity::Info, "est vide", "heure sans ligne")
            } else {
                (ConflictSeverity::Warning, "n'est pas généré", "aucune heure générée")
            };
            b.conflict(
                kind,
                severity,
                format!(
                    "L'écran « {name} » {state} {} : rien n'a été intégré dans l'heure.",
                    day_hour(local)
                ),
                schedule_conflict_text::default_advice(kind, Some(severity)),
                format!("créneau {n} · liste {code} · {} (heure locale) · {why}", invariant_day_hm(local)),
            );
            return;
        };
        if b.plan.integrated.iter().any(|x| x.list_id == list_id) {
            b.conflict(
                unavailable,
                ConflictSeverity::Warning,
                format!(
                    "L'écran « {} » est placé deux fois dans l'horloge : seul le premier créneau Écran l'intègre.",
                    screen.name
                ),
                "Retirez le créneau Écran en double dans l'onglet HORLOGES.",
                format!("créneau {n} · liste {} · horloge {}", screen.code, b.clock_code()),
            );
            return;
        }
        let total: i64 = screen.entries.iter().map(|x| i64::from(x.air_length_ms)).sum();
        for (k, line) in screen.entries.iter().enumerate() {
            let mut e = line.copy_for_screen(list_id, &screen.name, slot_id(slot));
            // Reprise : l'ecran entre dans la suite ou reste au passe d'un bloc (jamais a moitie).
            if k == 0 && !b.open_line(&mut e, slot, total) {
                return;
            }
            b.push_line(e);
        }
        b.plan.integrated.push(IntegratedScreen {
            list_id,
            code: screen.code.clone(),
            name: screen.name.clone(),
            lines: screen.entries.len(),
            air_ms: total as i32,
        });
    }

    fn place_fixed_item(&mut self, b: &mut Build, slot: &ClockSlot) {
        let wanted = slot.media_item_id.map(|id| id.to_string()).unwrap_or_default();
        let what = slot.label.clone().unwrap_or_else(|| format!("élément n° {wanted}"));
        let n = slot.position + 1;
        let Some(c) = slot.media_item_id.and_then(|id| self.ctx.catalog.by_id(id)).cloned() else {
            b.conflict(
                ScheduleConflictKind::ItemUnavailable,
                ConflictSeverity::Error,
                format!("L'élément fixe « {what} » du créneau {n} est introuvable, désactivé ou en doublon : il a été sauté."),
                "Choisissez un autre élément pour ce créneau dans l'onglet HORLOGES, ou réactivez-le dans la médiathèque.",
                format!("élément n° {wanted} · créneau {n} · horloge {}", b.clock_code()),
            );
            return;
        };
        if c.is_missing {
            b.conflict(
                ScheduleConflictKind::MissingFile,
                ConflictSeverity::Error,
                format!("« {what} » est programmé mais son fichier est introuvable sur le serveur : il a été sauté."),
                "Rescannez la médiathèque, ou remplacez l'élément dans l'horloge (onglet HORLOGES).",
                format!("élément n° {} · fichier {} · créneau {n}", c.id, c.file_path),
            );
            return;
        }
        let local = self.local(b.plan.hour_start_utc.add_ms(effective_start(b, slot)));
        if !c.is_available_at(local) {
            let bound = |d: Option<DateTime>| d.map_or_else(|| "…".to_owned(), dotnet::dmy);
            b.conflict(
                ScheduleConflictKind::ItemUnavailable,
                ConflictSeverity::Error,
                format!(
                    "« {what} » n'est pas diffusable à {} (hors dates de validité ou hors masque de diffusion) : il a été sauté.",
                    dotnet::hm(local)
                ),
                "Choisissez un autre élément pour ce créneau dans l'onglet HORLOGES, ou élargissez son masque de diffusion et ses dates dans la médiathèque.",
                format!(
                    "élément n° {} · {} (heure locale) · validité {} → {} · créneau {n}",
                    c.id,
                    dotnet::invariant_day_hms(local),
                    bound(c.start_date),
                    bound(c.end_date)
                ),
            );
            return;
        }
        let label = slot.label.as_deref().unwrap_or(&c.title);
        self.place(b, &PickOutcome::imposed(c.clone()), &c, slot, Some(label));
    }

    fn pick_and_place(&mut self, b: &mut Build, source: &PickSource, slot: &ClockSlot, label: Option<&str>) {
        let o = self.pick(b, source, slot, None);
        match &o.item {
            Some(item) => self.place(b, &o, item, slot, label),
            None => self.pick_failed(b, &o, slot, label, source),
        }
    }

    /// Echec d'un tirage ecrit pour l'operateur : source vide (categorie sans titre) ou aucun titre possible (masques, dates, duree).
    fn pick_failed(&self, b: &mut Build, o: &PickOutcome, slot: &ClockSlot, label: Option<&str>, source: &PickSource) {
        let kind = o.failure_kind.unwrap_or(ScheduleConflictKind::NoCandidate);
        let place = label.map_or_else(|| capitalize(&slot_name(slot)), |l| format!("Le créneau « {l} »"));
        let src = self.ctx.catalog.describe(source);
        let (message, advice) = if kind == ScheduleConflictKind::EmptySource {
            (
                format!("{place} tire dans {src}, qui ne contient aucun titre actif : rien n'a été programmé."),
                format!("Ajoutez des titres dans {src}, ou changez la source du créneau dans l'onglet HORLOGES."),
            )
        } else {
            (
                format!("{} {place} reste vide.", o.failure.as_deref().unwrap_or_default()),
                format!("Élargissez le masque de diffusion ou les dates de validité des titres de {src}, ou ajoutez-y des titres."),
            )
        };
        let detail = format!(
            "{} · créneau {} · horloge {}",
            o.detail.as_deref().unwrap_or_default(),
            slot.position + 1,
            b.clock_code()
        );
        b.conflict(kind, ConflictSeverity::Error, message, advice, detail);
    }

    fn pick(&mut self, b: &Build, source: &PickSource, slot: &ClockSlot, max_air_ms: Option<i32>) -> PickOutcome {
        self.pick_with(b, source, slot, |req| PickRequest {
            max_air_length_ms: max_air_ms,
            ..req
        })
    }

    /// Tirage a l'instant du prochain element, avec les contraintes que `adjust` ajoute a la demande.
    fn pick_with<'r>(
        &'r mut self,
        b: &'r Build,
        source: &'r PickSource,
        slot: &ClockSlot,
        adjust: impl FnOnce(PickRequest<'r>) -> PickRequest<'r>,
    ) -> PickOutcome {
        let at = b.plan.hour_start_utc.add_ms(effective_start(b, slot));
        let request = adjust(PickRequest {
            previous: self.previous.as_deref(),
            hour_category_counts: Some(&b.counts),
            previous_music: self.previous_music.as_deref().or(self.previous.as_deref()),
            ..PickRequest::new(source, at, at.in_zone(self.ctx.time_zone))
        });
        let ctx = &mut self.ctx;
        RotationSelector {
            catalog: &mut ctx.catalog,
            history: &ctx.history,
            rules: &ctx.rules,
            category_rules: &ctx.category_rules,
            rng: &mut ctx.rng,
        }
        .pick(&request)
    }

    fn place(&mut self, b: &mut Build, outcome: &PickOutcome, c: &Arc<Candidate>, slot: &ClockSlot, label: Option<&str>) {
        let mut e = PlannedEntry::from_candidate(c);
        e.clock_slot_id = slot_id(slot);
        e.source_label = label.map(str::to_owned);
        if !b.open_line(&mut e, slot, c.air_length_ms.into()) {
            return;
        }
        let at = b.plan.hour_start_utc.add_ms(b.t);
        let name = c.name();
        let why = outcome.violations.as_deref().unwrap_or("aucune règle enfreinte");
        let relaxed = outcome.relaxed_rules.unwrap_or_default();
        let written = if outcome.relax_level >= MAX_RELAX_LEVEL {
            // Dernier palier : aucun titre ne respectait les regles, meme assouplies. Erreur, toujours ecrite.
            let pool = if outcome.eligible <= 1 {
                "c'était le seul titre disponible".to_owned()
            } else {
                format!("aucun des {} titres disponibles ne convenait", outcome.eligible)
            };
            Some((
                ConflictSeverity::Error,
                format!("règles ignorées : {why}"),
                format!("Aucun titre ne respectait les règles : {name} passe alors que {why} ({pool})."),
            ))
        } else if outcome.relax_level > 0 {
            Some((
                ConflictSeverity::Warning,
                format!("{relaxed} : {why}"),
                format!("{name} : {relaxed} pour trouver un titre — {why}."),
            ))
        } else if outcome.penalty > 0.0 {
            // Budget de penalite (MaxPenalty > 0) : la regle enfreinte est acceptee, mais toujours ecrite (ADR-0027).
            Some((
                ConflictSeverity::Info,
                format!("écart accepté : {why}"),
                format!("{name} : {why}, écart accepté dans le budget de pénalité."),
            ))
        } else {
            None
        };
        if let Some((severity, note, message)) = written {
            e.note = Some(note);
            let kind = ScheduleConflictKind::RuleRelaxed;
            b.conflict(
                kind,
                severity,
                message,
                schedule_conflict_text::default_advice(kind, Some(severity)),
                outcome.detail.clone().unwrap_or_default(),
            );
        }
        self.ctx.history.record(c, at);
        self.ctx.catalog.touch(c, at);
        if let Some(category) = c.category_id {
            *b.counts.entry(category).or_default() += 1;
        }
        b.push_line(e);
        self.previous = Some(c.clone());
        if c.kind == ItemKind::Music {
            self.previous_music = Some(c.clone());
        }
    }

    fn local(&self, utc: DateTime) -> DateTime {
        utc.in_zone(self.ctx.time_zone)
    }
}

/// Identifiant du creneau, `None` pour un creneau pas encore enregistre.
fn slot_id(slot: &ClockSlot) -> Option<i32> {
    (slot.id != 0).then_some(slot.id)
}

/// Prochain repere ou creneau a heure fixe / souple apres le creneau `index` : la cible d'un remplissage sans « jusqu'à ». Un creneau vide dans cette heure (ecran
/// pub sans reservation, creneau Ecran sans heure d'ecran) reste une cible (le bloc garde sa structure) mais son heure ne passe a aucun autre element : jamais de
/// repere orphelin.
fn next_timed_offset(slots: &[ClockSlot], index: usize) -> Option<i32> {
    slots[index + 1..]
        .iter()
        .find(|s| s.kind == ClockSlotKind::Marker || s.timing != 0)
        .map(|s| s.offset_ms)
}

/// Heure d'un creneau Ecran a heure fixe / souple qui suit immediatement un remplissage (et sera integre : heure d'ecran generee, non vide, pas deja passee a
/// l'antenne) : le remplissage vise cette heure meme si sa borne « jusqu'à » est plus tot (horloges importees de mAirList : « Bloc 1 jusqu'à 14:30 » puis l'ecran a
/// 15:00), sinon un trou resterait avant l'ecran. `None` sinon.
fn timed_screen_after(b: &Build, slots: &[ClockSlot], index: usize) -> Option<i32> {
    let next = slots
        .get(index + 1)
        .filter(|s| s.kind == ClockSlotKind::ListInsert && s.timing != 0)?;
    b.integrable.contains_key(&next.log_list_id?).then_some(next.offset_ms)
}

/// Heure fixe / souple d'un creneau pour son prochain element : celle du creneau tant que son premier element n'est pas place, sinon le repere en attente (Marker
/// precedent). Un creneau a plusieurs elements ne donne son heure qu'au premier (les suivants enchainent).
fn slot_timing(b: &Build, slot: &ClockSlot) -> Option<SlotTiming> {
    if slot.timing != 0 && b.timed_slot_done != Some(slot.position) {
        Some(SlotTiming {
            timing: EntryTiming::from_value(slot.timing),
            offset_ms: slot.offset_ms,
        })
    } else {
        b.pending
    }
}

/// Instant de depart du prochain element, compte tenu d'un repere en attente ou d'une heure fixe portee par le creneau ([`air_time::next_start_at_ms`]).
fn effective_start(b: &Build, slot: &ClockSlot) -> i64 {
    slot_timing(b, slot).map_or(b.t, |tm| air_time::next_start_at_ms(b.t, 0, tm.timing, Some(tm.offset_ms.into())))
}

/// « le créneau 3 », « le remplissage (créneau 3) », « le créneau « Hit » » : comment on nomme un creneau a l'operateur.
fn slot_name(slot: &ClockSlot) -> String {
    let n = slot.position + 1;
    match slot.label.as_deref() {
        Some(label) if !text::is_blank(Some(label)) => format!("le créneau « {label} »"),
        _ if slot.kind == ClockSlotKind::Fill => format!("le remplissage (créneau {n})"),
        _ => format!("le créneau {n}"),
    }
}

/// Creneaux d'un bloc de la sequence ; une sequence sans ce bloc rend tous ses creneaux (sequence a un seul bloc).
pub fn block_slots(template: &MusicTemplate, block: i32) -> Vec<&MusicTemplateSlot> {
    let mut own: Vec<&MusicTemplateSlot> = template.slots.iter().filter(|s| s.block == block).collect();
    if own.is_empty() {
        own = template.slots.iter().collect();
    }
    own.sort_by_key(|s| s.position);
    own
}

/// Nombre de titres d'un creneau « Extraits à venir » (3 par defaut).
fn hook_count(slot: &ClockSlot) -> i32 {
    slot.max_items.unwrap_or(3).clamp(1, 10)
}

/// « Extraits à venir » (ADR-0029) : element a rendre par l'automation.
fn place_hook(b: &mut Build, slot: &ClockSlot) {
    let count = hook_count(slot);
    let ms = count * HOOK_NOMINAL_MS;
    let title = slot.label.clone().unwrap_or_else(|| "Extraits à venir".to_owned());
    let e = PlannedEntry {
        kind: ItemKind::Hook,
        title: title.clone(),
        file_path: format!("{}{count}", PlaylistEntry::HOOK_SCHEME),
        duration_ms: ms,
        air_length_ms: ms,
        cues: CuePointsDto {
            cue_out_ms: Some(ms),
            segue_ms: Some(ms),
            ..CuePointsDto::default()
        },
        fade_out_ms: 0,
        clock_slot_id: slot_id(slot),
        source_label: Some(title),
        ..PlannedEntry::default()
    };
    place_line(b, slot, e);
}

/// Emplacement voice track (complement ADR-0014 du 2026-11-02) : ligne Voicetrack sans media, « à enregistrer », de la duree nominale du creneau (20 s par defaut)
/// comptee dans le minutage de l'heure ; l'animateur la remplit depuis le poste. Elle prend l'heure fixe du creneau comme un element. Un emplacement ne sert que
/// dans la liste principale (un ecran pub n'a pas de voix a preparer) : ailleurs il est ignore, et c'est ecrit.
fn place_voice_slot(b: &mut Build, slot: &ClockSlot) {
    if b.log_list_id != LogListDto::MAIN_ID {
        let n = slot.position + 1;
        b.conflict(
            ScheduleConflictKind::ItemUnavailable,
            ConflictSeverity::Warning,
            format!("L'emplacement voice track du créneau {n} n'a de sens que dans une horloge de la liste principale : il a été ignoré."),
            "Retirez ce créneau de l'horloge de l'écran et placez la voix dans l'horloge principale (onglet HORLOGES).",
            format!("créneau {n} · horloge {} · liste générée {}", b.clock_code(), b.log_list_id),
        );
        return;
    }
    let ms = voice_slot_rules::nominal(slot.duration_ms);
    let label = slot.label.as_deref().map(str::trim).filter(|l| !l.is_empty());
    let e = PlannedEntry {
        kind: ItemKind::Voicetrack,
        title: voice_slot_rules::title(label).to_owned(),
        artist: voice_track_conventions::ARTIST.to_owned(),
        duration_ms: ms,
        air_length_ms: ms,
        cues: CuePointsDto {
            cue_out_ms: Some(ms),
            segue_ms: Some(ms),
            fade_out_ms: Some(0),
            ..CuePointsDto::default()
        },
        fade_out_ms: 0,
        clock_slot_id: slot_id(slot),
        source_label: label.map(str::to_owned),
        note: Some(voice_slot_rules::PENDING_NOTE.to_owned()),
        voice_slot_ms: Some(ms),
        ..PlannedEntry::default()
    };
    place_line(b, slot, e);
}

fn place_line(b: &mut Build, slot: &ClockSlot, mut e: PlannedEntry) {
    let line = e.air_length_ms.into();
    if b.open_line(&mut e, slot, line) {
        b.push_line(e);
    }
}

/// « le lundi 21/09 à 12 h » en heure locale de la station.
pub fn day_hour(local: DateTime) -> String {
    format!("le {} {} à {:02} h", dotnet::day_name(local), dotnet::dm(local), local.hour())
}
