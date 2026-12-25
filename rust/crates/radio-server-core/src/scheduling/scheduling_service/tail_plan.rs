//! « Régénérer la suite » : le tirage de la suite d'une heure deja chargee.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use chrono::TimeDelta;
use indexmap::IndexSet;
use radio_audio::TimeSpan;
use radio_contracts::{ClockSlotKind, DateTime, DateTimeKind, ItemKind};

use super::SchedulingService;
use super::generation::{Context, Scope};
use super::screens::{MAIN, load_screen_hours, load_screens};
use crate::grid_time::floor_hour;
use crate::scheduling::dotnet::DotnetRandom;
use crate::scheduling::error::Result;
use crate::scheduling::loaded_hour_tail::Occurrence;
use crate::scheduling::log_generator::{HOUR_MS, HourPlan, HourRequest, LogGenerator, PlannedEntry, ResumePoint};
use crate::scheduling::screen_reservation::{ScreenBreak, ScreenHour, screen_integration};
use crate::support::{compute, lock};

/// Ce qu'il faut savoir d'une heure chargee pour tirer sa suite (complement ADR-0011 du 2026-11-08, [`SchedulingService::plan_loaded_tail`]).
#[derive(Debug, Clone, Default)]
pub struct TailRequest {
    /// Depart de la suite depuis le debut de l'heure.
    pub at_ms: i32,
    /// Arret de la suite (depart de la premiere ligne a venir qui suit), `None` = la fin de l'heure.
    pub until_ms: Option<i32>,
    /// Elements diffuses, a l'antenne ou qui restent dans la playlist (element et instant) : ils comptent dans les separations et, dans l'heure, dans le plafond par
    /// categorie.
    pub aired: Vec<(i64, DateTime)>,
    /// Lignes de playlist qui vont etre remplacees, hors de l'historique.
    pub replaced_playlist_ids: Vec<i64>,
    /// Ce qui passe juste avant la suite.
    pub previous_media_id: Option<i64>,
    pub previous_music_media_id: Option<i64>,
    /// Ecrans de l'heure entierement dans la suite, recopies a leur creneau.
    pub integrable_screens: IndexSet<i32>,
    /// Spots et infos remplaces (element, rang de l'element dans l'heure), a replacer (seul un spot ou une info tires dans une categorie peut ceder la place a un
    /// autre de la meme categorie, voir [`TailPlan`]).
    pub obligations: IndexSet<Occurrence>,
    /// Les autres spots et infos de l'heure, jamais tires une seconde fois.
    pub elsewhere: HashSet<Occurrence>,
    /// Temps garde avant l'arret pour des spots et infos (second tirage).
    pub stop_reserve_ms: i32,
    pub seed: Option<i32>,
    /// L'instant present depuis le debut de l'heure : les ecrans que leur evenement inserera encore sont reserves.
    pub now_ms: Option<i32>,
}

/// Suite tiree.
#[derive(Debug, Clone)]
pub struct TailPlan {
    /// Lignes de la suite, conflits.
    pub plan: HourPlan,
    /// Horloge et sequence que la grille donne a l'heure.
    pub clock_id: Option<i32>,
    pub clock_name: Option<String>,
    pub sequence_id: Option<i32>,
    pub sequence_name: Option<String>,
    /// Tolerance de duree de la station.
    pub tolerance: TimeSpan,
    /// Spots et infos de la suite que l'horloge place a coup sur et que le tirage n'a pas replaces avant l'arret.
    pub missing_obligations: Vec<Occurrence>,
    /// Spots et infos de la suite que la nouvelle horloge ne prevoit plus (ni element fixe, ni campagne, ni un autre de la meme categorie a leur place).
    pub dropped_obligations: Vec<Occurrence>,
    /// Ecrans de la suite que l'horloge recopie mais que le tirage n'a pas places avant l'arret.
    pub missing_screens: Vec<i32>,
    /// Ceux que la nouvelle horloge ne recopie plus (aucun creneau Ecran).
    pub dropped_screens: Vec<i32>,
    /// Ecrans que leur evenement inserera encore (pas encore dans la playlist), a leur instant de tir : la duree de l'heure les place comme l'antenne.
    pub screens_to_come: Vec<ScreenBreak>,
}

/// Spots et infos (hors ecrans) : chaque occurrence produite par le tirage prend le rang suivant de son element, dans l'ordre de l'horloge (le deroule a blanc
/// compris), comme dans le log de l'heure. Le rang reste sur la ligne : calcule une fois.
#[derive(Default)]
struct Ranks(Mutex<HashMap<i64, i32>>);

impl Ranks {
    fn occurrence(&self, e: &mut PlannedEntry) -> Option<Occurrence> {
        let media = e
            .media_item_id
            .filter(|_| e.screen_list_id.is_none() && matches!(e.kind, ItemKind::Ad | ItemKind::News))?;
        let rank = *e.occurrence.get_or_insert_with(|| {
            let mut next = lock(&self.0);
            let next = next.entry(media).or_default();
            *next += 1;
            *next - 1
        });
        Some((media, rank))
    }
}

impl SchedulingService {
    /// Tire la suite d'une heure principale deja chargee a partir de `request.at_ms` : meme moteur, memes horloges, sequences, regles et historique qu'une generation,
    /// l'horloge que la grille donne maintenant a l'heure, deroulee a blanc jusqu'au point de reprise ([`ResumePoint`]). Rien n'est ecrit : l'appelant (le chargeur)
    /// verifie le resultat, remplace les lignes dans la playlist puis dans le log. L'appelant tient le verrou de generation.
    pub async fn plan_loaded_tail(&self, station_id: i32, hour_start_utc: DateTime, request: &TailRequest) -> Result<TailPlan> {
        let hour = floor_hour(hour_start_utc.with_kind(DateTimeKind::Utc));
        let end = hour + TimeDelta::hours(1);
        let mut db = self.db.context();
        let scope = Scope {
            station_id,
            from_utc: hour,
            to_utc: end,
            replaced_hours: &[hour],
            log_list_id: MAIN,
            replaced_playlist_ids: &request.replaced_playlist_ids,
        };
        let mut ctx = Context::load(&mut db, scope).await?;
        let tz = ctx.time_zone();
        let mut counts: HashMap<i32, i32> = HashMap::new();
        for (id, at) in &request.aired {
            let g = &mut ctx.generation;
            let Some(c) = g.catalog.by_id(*id).cloned() else { continue };
            g.history.record(&c, *at);
            g.catalog.touch(&c, *at);
            // Plafond par categorie : seulement ce qui passe dans cette heure (pas un ajout a la main d'une heure suivante).
            if let Some(category) = c.category_id.filter(|_| *at >= hour && *at < end) {
                *counts.entry(category).or_default() += 1;
            }
        }
        let screens = load_screens(&mut db, station_id, tz, &[hour]).await?;
        // Ecrans dans l'heure : recopies seulement s'ils sont encore entierement a venir ; un ecran passe ou commence reste tel quel (etat « chargee »).
        let known = load_screen_hours(&mut db, station_id, &[hour], Some(&ctx.generation.catalog)).await?;
        // Deja dans l'heure ou deja inseres par leur evenement : jamais signales « non inseres ».
        let already_in: Vec<i32> = known.values().filter(|s| s.state != 0).map(|s| s.list_id).collect();
        let with_state = |((list, hour), screen): ((i32, DateTime), Arc<ScreenHour>)| {
            let state = if request.integrable_screens.contains(&list) {
                screen_integration::INTEGRATED_STATE
            } else {
                1
            };
            let screen = ScreenHour {
                state,
                ..(*screen).clone()
            };
            ((list, hour), Arc::new(screen))
        };
        ctx.generation.screen_hours = known.into_iter().map(with_state).collect();
        ctx.generation.rng = DotnetRandom::with_seed(request.seed);
        let (clock, template) = ctx.sources(hour);
        let candidate = |id: Option<i64>| id.and_then(|id| ctx.generation.catalog.by_id(id)).cloned();
        let previous = candidate(request.previous_media_id).or_else(|| ctx.previous.clone());
        let previous_music = candidate(request.previous_music_media_id).or_else(|| previous.clone().filter(|c| c.kind == ItemKind::Music));
        let tolerance = ctx.generation.tolerance();
        let mut generator = LogGenerator {
            previous,
            previous_music,
            ..LogGenerator::new(ctx.generation)
        };

        // Spots et infos de la suite : a replacer (le deroule a blanc ne les laisse jamais au passe). Si le nouveau tirage ne replace pas l'un d'eux :
        //  - l'horloge le place a coup sur (element fixe d'un creneau, spot reserve par une campagne de la liste principale) : il n'a pas trouve sa place avant
        //    l'arret (`missing_obligations` : second tirage, sinon refus) ;
        //  - sinon, la nouvelle suite place un autre spot ou info de la meme categorie, tire dans la categorie (ni element fixe ni campagne) : rotation d'une
        //    categorie, pas une perte ;
        //  - sinon, la nouvelle horloge ne le prevoit plus (`dropped_obligations`) : refus, jamais de spot retire en silence.
        let ranks = Ranks::default();
        let must_keep = |e: &mut PlannedEntry| match e.screen_list_id {
            Some(list) => request.integrable_screens.contains(&list),
            None => ranks.occurrence(e).is_some_and(|o| request.obligations.contains(&o)),
        };
        let already_there = |e: &mut PlannedEntry| ranks.occurrence(e).is_some_and(|o| request.elsewhere.contains(&o));
        let at_ms = request.at_ms.clamp(0, HOUR_MS);
        let now_ms = request.now_ms.unwrap_or(at_ms).min(at_ms);
        let breaks = screens.for_hour(hour, &already_in);
        let to_draw = HourRequest {
            hour_start_utc: hour,
            clock: clock.clone(),
            grid_template: template.clone(),
            log_list_id: MAIN,
            target_ms: Some(ctx.target_ms),
            screens: &breaks,
            resume: Some(ResumePoint {
                at_ms,
                must_keep: Some(Box::new(must_keep)),
                counts,
                until_ms: request.until_ms.map(|u| u.clamp(at_ms, HOUR_MS)),
                already_there: Some(Box::new(already_there)),
                stop_reserve_ms: request.stop_reserve_ms.max(0),
                now_ms: Some(now_ms),
            }),
        };
        let mut plan = compute(|| generator.generate_hour(to_draw));
        let in_hour: Vec<i32> = plan.integrated.iter().map(|i| i.list_id).chain(already_in).collect();
        plan.conflicts.extend(screens.conflicts(hour, tz, &in_hour));

        // Ce que l'horloge place a coup sur : les elements fixes de ses creneaux tels que l'heure les a deroules (`plan.slots` : un creneau Condition y est
        // l'element fixe du cas retenu pour cette heure, complement ADR-0011 du 2026-11-11 ; un flash venu d'un cas n'est donc jamais « plus prévu par l'horloge »),
        // et les spots reserves par les campagnes de la liste principale.
        let fixed = plan
            .slots
            .iter()
            .filter(|s| s.kind == ClockSlotKind::Item)
            .filter_map(|s| s.media_item_id);
        let booked: HashSet<i64> = fixed.chain(generator.ctx.campaigns.iter().map(|c| c.media_item_id)).collect();
        let occurrences: Vec<Option<Occurrence>> = plan.entries.iter_mut().map(|e| ranks.occurrence(e)).collect();
        let placed: HashSet<Occurrence> = occurrences.iter().flatten().copied().collect();
        let (missing_obligations, not_booked): (Vec<Occurrence>, Vec<Occurrence>) = request
            .obligations
            .iter()
            .copied()
            .filter(|o| !placed.contains(o))
            .partition(|(media, _)| booked.contains(media));
        let mut substitutes: HashMap<i32, i32> = HashMap::new();
        for (e, o) in plan.entries.iter().zip(&occurrences) {
            let drawn = o.is_some_and(|o| !booked.contains(&o.0) && !request.obligations.contains(&o));
            if let Some(category) = e.category_id.filter(|_| drawn) {
                *substitutes.entry(category).or_default() += 1;
            }
        }
        let replaced = |(media, _): &Occurrence| {
            let category = generator.ctx.catalog.by_id(*media).and_then(|c| c.category_id);
            match category.and_then(|c| substitutes.get_mut(&c)).filter(|left| **left > 0) {
                Some(left) => {
                    *left -= 1;
                    true
                }
                None => false,
            }
        };
        let (_, dropped_obligations): (Vec<Occurrence>, Vec<Occurrence>) = not_booked.into_iter().partition(replaced);
        let in_clock = |list: &i32| {
            clock.as_ref().is_some_and(|c| {
                c.slots
                    .iter()
                    .any(|s| s.kind == ClockSlotKind::ListInsert && s.log_list_id == Some(*list))
            })
        };
        let (missing_screens, dropped_screens) = request
            .integrable_screens
            .iter()
            .copied()
            .filter(|id| !plan.integrated.iter().any(|i| i.list_id == *id))
            .partition(in_clock);
        Ok(TailPlan {
            plan,
            clock_id: clock.as_ref().map(|c| c.id),
            clock_name: clock.as_ref().map(|c| c.name.clone()),
            sequence_id: template.as_ref().map(|t| t.id),
            sequence_name: template.as_ref().map(|t| t.name.clone()),
            tolerance,
            missing_obligations,
            dropped_obligations,
            missing_screens,
            dropped_screens,
            // Ecrans que leur evenement inserera encore (tir a partir de maintenant), avant ou apres la reprise.
            screens_to_come: breaks.into_iter().filter(|b| b.offset_ms >= now_ms).collect(),
        })
    }
}
