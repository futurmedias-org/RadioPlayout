//! Remplissages : titres tires en boucle, et choix de la fin d'un bloc.

use std::sync::Arc;

use radio_contracts::{ClockSlotKind, ItemKind, LogListDto, voice_slot_rules};
use radio_server_data::{ClockSlot, MusicTemplate, PickSource};

use super::{Build, HOOK_NOMINAL_MS, LogGenerator, block_slots, hook_count};
use crate::scheduling::catalog::Candidate;
use crate::scheduling::rotation_selector::{PickOutcome, PickRequest};
use crate::scheduling::screen_reservation::saturate;

/// Fenetre de fin d'un remplissage (complement ADR-0011 du 2026-09-29) : la fin du dernier titre (son enchainement) tombe entre 5 s avant la cible (moins si la
/// tolerance de la station est plus serree) et 10 s apres, de preference apres : un leger debordement est coupe en fondu par le repere (ou decale un repere
/// souple), un trou avant une heure fixe appelle un bouche-trou.
pub const FILL_EARLY_MS: i64 = 5_000;
pub const FILL_LATE_MS: i64 = 10_000;

/// Tant que le bloc peut encore continuer normalement, le titre qui le finit pile doit etre dans cette part du bassin, la moins recemment diffusee (complement
/// ADR-0011 du 2026-11-05) : sans cela, les rares titres dont la duree tombe juste reviennent toutes les 4 h, seule la separation les arrete.
pub const FIT_OLDEST_SHARE: f64 = 0.5;

/// Note d'un element qui prend la place de l'habillage du tour (complement ADR-0011 du 2026-11-17).
pub const STAND_IN_NOTE: &str = "à la place de l'habillage de la séquence : aucun ne laissait finir le bloc dans sa fenêtre";

/// Habillage court : jingle, top (Id) ou sweeper d'au plus [`IMAGING_MAX_MS`]. Une voix, une info, un flux, un tapis ou un element de plusieurs minutes n'en est
/// pas : la sequence ne le place pas « entre deux titres » comme une transition, et le garder a la place d'un titre deplacerait la fin du bloc de plusieurs
/// minutes. Une minute couvre les promos et sweepers longs sans prendre les chroniques.
pub const IMAGING_MAX_MS: i32 = 60_000;

pub fn is_imaging_item(c: &Candidate) -> bool {
    matches!(c.kind, ItemKind::Jingle | ItemKind::Id | ItemKind::Sweeper) && c.air_length_ms <= IMAGING_MAX_MS
}

/// Lignes refusees de suite par une reprise avant d'abandonner un remplissage.
const MAX_REFUSED: i32 = 200;

/// Une source du bloc et son libelle.
struct FillSourceSlot<'a> {
    source: &'a PickSource,
    label: Option<&'a str>,
    /// Ses durees dans [`Build::sources`].
    stats: usize,
}

/// Fin d'un remplissage : bord avant de la fenetre (ms) et sources du cycle.
struct FillEnd<'a> {
    early_ms: i64,
    sources: Vec<FillSourceSlot<'a>>,
    /// Temps d'antenne tries des elements diffusables du bloc qui ne sont pas de l'habillage court (cache, [`LogGenerator::keep_possible`]).
    title_lengths: Option<Vec<i32>>,
}

impl FillEnd<'_> {
    fn stats(&self, position: usize) -> usize {
        self.sources[position % self.sources.len()].stats
    }

    /// Les autres sources du bloc, dans l'ordre du cycle a partir de la source du tour (chacune une fois).
    fn others(&self, index: usize) -> Vec<usize> {
        let mut seen = vec![self.sources[index].stats];
        let mut others = Vec::new();
        for k in 1..self.sources.len() {
            let other = (index + k) % self.sources.len();
            if !seen.contains(&self.sources[other].stats) {
                seen.push(self.sources[other].stats);
                others.push(other);
            }
        }
        others
    }
}

/// Temps d'antenne des elements diffusables d'une source pendant l'heure generee : minimum, maximum, 1er et 9e deciles.
#[derive(Debug, Clone, Copy)]
pub(super) struct Lengths {
    min: i64,
    max: i64,
    low: i64,
    high: i64,
}

/// Durees d'une source pendant l'heure generee, calculees une fois par heure (les masques de diffusion sont a l'heure).
pub(super) struct SourceStats {
    source: PickSource,
    /// `None` = aucun element diffusable.
    lengths: Option<Lengths>,
    /// Temps d'antenne tries d'une source d'habillage : ses elements diffusables, tous de l'habillage court ([`is_imaging_item`]) ; `None` = pas une source
    /// d'habillage (titres, voix, infos, elements longs, source vide ou mixte).
    imaging: Option<Vec<i32>>,
    /// Temps d'antenne tries de ses elements qui ne sont pas de l'habillage court.
    titles: Vec<i32>,
    /// Temps d'antenne median, elements sans duree compris.
    median: i32,
}

/// Le remplissage en cours : creneau, bornes et tour de la sequence.
struct Turn<'a> {
    slot: &'a ClockSlot,
    index: usize,
    cycle: usize,
    remaining: i64,
    picks_left: i32,
    /// Au tour d'un habillage, aucun habillage ne pouvait etre garde en respectant les regles et en laissant une fin dans la fenetre ; les autres sources du bloc
    /// le remplacent comme avant ([`LogGenerator::stand_in_filter`] rend `None`).
    allow_titles: bool,
    /// Un titre a ete refuse au tour d'un habillage.
    refused: bool,
}

/// Contraintes d'un tirage de fin de remplissage ; `strict` : regles respectees ou rien.
#[derive(Default)]
struct Fit<'a> {
    fits: Option<&'a dyn Fn(i32) -> bool>,
    prefer_ms: Option<i64>,
    strict: bool,
    oldest_share: Option<f64>,
    accept: Option<fn(&Candidate) -> bool>,
}

impl LogGenerator {
    /// Remplissage : titres tires en boucle sur les sources (creneau ou bloc de sequence) jusqu'a la cible (« jusqu'à », sinon prochain repere, sinon fin de
    /// l'heure, moins ce que les creneaux fixes suivants occuperont), mesures au temps d'antenne effectif. Loin de la fin, tirage normal ; pres de la fin, le
    /// titre est choisi pour que l'heure finisse dans la fenetre ([`LogGenerator::pick_to_fit`]).
    pub(super) fn fill(&mut self, b: &mut Build, slots: &[ClockSlot], at: usize, grid_template: Option<&Arc<MusicTemplate>>) {
        let slot = &slots[at];
        let next_timed = super::next_timed_offset(slots, at);
        let reserve_ms = self.reserve_after(b, slots, at, grid_template);
        // Un ecran a heure fixe juste apres le remplissage : le bloc vise l'heure de l'ecran (l'ecran part a 15:00 pile, sans trou devant lui).
        let mut target = match slot.fill_until_ms {
            Some(until) => super::timed_screen_after(b, slots, at).map_or(until, |at| at.max(until)).into(),
            None => i64::from(next_timed.unwrap_or(b.target_ms)) - reserve_ms,
        };
        // Heure complete, ecrans compris : la fin de l'heure reserve tous les ecrans pas encore places ; un repere, ceux qui passeront avant lui.
        let mut end_of_hour = slot.fill_until_ms.is_none() && next_timed.is_none();
        // Reprise bornee : le remplissage finit au depart de la ligne gardee qui suit (elle et ce qui la suit sont deja dans la playlist), moins le temps des
        // spots et infos de la suite qui doivent encore passer avant elle (second tirage : `stop_reserve_ms`).
        if let Some(resume) = &b.resume
            && let Some(until) = resume.until_ms
        {
            let stop = i64::from(until - resume.stop_reserve_ms);
            if stop < target {
                target = stop;
                end_of_hour = false;
            }
        }
        let template = if slot.music_template_id.is_some() || (slot.source.is_empty() && grid_template.is_some()) {
            let Some(template) = self.resolve_template(b, slot, grid_template) else {
                return;
            };
            Some(template)
        } else {
            None
        };
        let mut sources: Vec<FillSourceSlot> = Vec::new();
        for ts in template.as_deref().map(|t| block_slots(t, slot.block)).unwrap_or_default() {
            sources.push(FillSourceSlot {
                source: &ts.source,
                label: ts.label.as_deref().or(slot.label.as_deref()),
                stats: self.stats(b, &ts.source),
            });
        }
        if sources.is_empty() {
            sources.push(FillSourceSlot {
                source: &slot.source,
                label: slot.label.as_deref(),
                stats: self.stats(b, &slot.source),
            });
        }
        let mut end = FillEnd {
            early_ms: FILL_EARLY_MS.min(self.ctx.tolerance().ticks() / radio_audio::TimeSpan::TICKS_PER_MILLISECOND),
            sources,
            title_lengths: None,
        };

        // Rien ne fait avancer l'heure : sources sans aucune duree (commandes), ou lignes toujours refusees par une reprise. Le C# tournait sans fin.
        let timeless = slot.max_items.is_none() && end.sources.iter().all(|s| b.sources[s.stats].lengths.is_none());
        let mut refused_in_a_row = 0;

        let mut count = 0;
        while !b.stopped && slot.max_items.is_none_or(|max| count < max) {
            let start = super::effective_start(b, slot);
            let remaining = target - start - b.screens_before(start, target, end_of_hour);
            if remaining <= end.early_ms {
                break;
            }
            let mut turn = Turn {
                slot,
                index: count as usize % end.sources.len(),
                cycle: count as usize,
                remaining,
                picks_left: slot.max_items.map_or(i32::MAX, |m| m - count),
                allow_titles: false,
                refused: false,
            };
            let imaging_turn = b.sources[end.stats(turn.index)].imaging.is_some();
            // Rien : au plus 10 s avant la cible et rien ne finit dans la fenetre, un titre de plus deborderait de plusieurs minutes.
            let Some((o, index)) = self.pick_to_fit(b, &mut end, &mut turn) else {
                break;
            };
            let FillSourceSlot { source, label, .. } = end.sources[index];
            let Some(item) = o.item.clone() else {
                self.pick_failed(b, &o, slot, label, source);
                break;
            };
            let placed = b.plan.entries.len();
            self.place(b, &o, &item, slot, label);
            refused_in_a_row = if b.plan.entries.len() > placed || super::effective_start(b, slot) > start {
                0
            } else {
                refused_in_a_row + 1
            };
            if refused_in_a_row >= MAX_REFUSED {
                break;
            }
            // Au tour d'un habillage, un element d'une autre source qui n'en est pas (comportement d'avant, faute d'habillage qui laisse finir le bloc) :
            // c'est ecrit sur sa ligne, comme les autres ajustements.
            if imaging_turn && !is_imaging_item(&item) && b.plan.entries.len() > placed {
                let e = b.plan.entries.last_mut().expect("ligne placee");
                e.note = Some(match e.note.as_deref() {
                    None | Some("") => STAND_IN_NOTE.to_owned(),
                    Some(note) => format!("{note} · {STAND_IN_NOTE}"),
                });
            }
            count += 1;
            if timeless && count as usize >= end.sources.len() {
                break;
            }
        }
    }

    /// Un titre du remplissage (et l'indice de sa source). Loin de la fin : tirage normal. Pres de la fin, pour que l'heure finisse dans la fenetre, regles de
    /// rotation respectees d'abord : 1) un element qui finit 0 a 10 s apres la cible (sinon juste avant), de la source du tour puis des autres sources du bloc
    /// (un jingle a la place du dernier titre), pourvu que ce soit son tour de passer ([`FIT_OLDEST_SHARE`]) ; 2) un titre qui laisse un reste que les sources
    /// suivantes du cycle peuvent finir dans la fenetre ; 2 bis) le titre qui finit pile, meme s'il est passe recemment ; 3) si le moindre titre du tour
    /// deborderait de beaucoup, un element plus court d'une autre source ; 4) a defaut, la meme chose en assouplissant les regles (toujours ecrit), puis le
    /// titre dont la fin tombe au plus pres de +5 s. `None` = s'arreter la : il manque au plus 10 s et rien ne finit dans la fenetre (un titre de plus serait
    /// coupe apres quelques secondes ; le bouche-trou couvre ce trou court).
    ///
    /// Alternance : au tour d'un habillage court, une autre source ne le remplace que par de l'habillage ([`LogGenerator::stand_in_filter`]). Si un titre a
    /// ainsi ete refuse, l'habillage du tour dont la duree laisse un titre finir le bloc dans la fenetre passe, regles respectees ; s'il n'y en a pas, le tirage
    /// reprend exactement comme avant (`allow_titles`) : le titre d'une autre source finit le bloc, et c'est ecrit sur sa ligne.
    fn pick_to_fit(&mut self, b: &Build, end: &mut FillEnd, turn: &mut Turn) -> Option<(PickOutcome, usize)> {
        let (index, remaining, picks_left, early) = (turn.index, turn.remaining, turn.picks_left, end.early_ms);
        let src = end.sources[index].source;
        let slot = turn.slot;
        // Source vide : l'echec est ecrit par l'appelant.
        let Some(r) = b.sources[end.stats(index)].lengths else {
            return Some((self.pick(b, src, slot, None), index));
        };
        // Loin de la fin : quel que soit le titre tire, le reste pourra encore finir dans la fenetre. Tirage normal.
        if picks_left > 1 && continuous_from(b, end, turn.cycle + 1, picks_left - 1).is_some_and(|from| remaining - r.max >= from) {
            return Some((self.pick(b, src, slot, None), index));
        }

        if let Some(due) = self.finish_any(b, end, turn, true, Some(FIT_OLDEST_SHARE)) {
            return Some(due);
        }
        if turn.refused {
            // Un titre aurait fini le bloc au tour de l'habillage : l'habillage dont la duree laisse un titre du bloc finir dans la fenetre juste apres lui,
            // regles respectees. Sinon, rien ne permet de garder l'habillage : le tirage reprend comme avant (les tentatives refusees n'ont rien tire).
            let titles = title_lengths(b, end);
            let leaves_an_end = |l: i32| any_in(titles, remaining - i64::from(l) - early, remaining - i64::from(l) + FILL_LATE_MS);
            let kept = self.pick_fitting(
                b,
                src,
                slot,
                Fit {
                    fits: Some(&leaves_an_end),
                    strict: true,
                    ..Fit::default()
                },
            );
            if kept.success() {
                return Some((kept, index));
            }
            turn.allow_titles = true;
            if let Some(before) = self.finish_any(b, end, turn, true, Some(FIT_OLDEST_SHARE)) {
                return Some(before);
            }
        }
        for strict in [true, false] {
            if strict && remaining > FILL_LATE_MS && picks_left > 1 {
                let goes_on = |l: i32| {
                    let rest = remaining - i64::from(l);
                    rest > early && reachable(b, end, turn.cycle + 1, rest, picks_left - 1)
                };
                let go = self.pick_fitting(
                    b,
                    src,
                    slot,
                    Fit {
                        fits: Some(&goes_on),
                        strict: true,
                        ..Fit::default()
                    },
                );
                if go.success() {
                    return Some((go, index));
                }
            }
            if let Some(done) = self.finish_any(b, end, turn, strict, None) {
                return Some(done);
            }
            if remaining <= FILL_LATE_MS {
                continue; // il manque au plus 10 s : finir, ou s'arreter
            }
            if picks_left > 1 && remaining < r.min {
                // Le moindre titre de la source du tour deborderait de beaucoup : un element plus court d'une autre source du bloc (jingle, top) rapproche la
                // fin sans la depasser ; le tour suivant la termine.
                for other in end.others(index) {
                    if b.sources[end.stats(other)].lengths.is_none_or(|ra| ra.min > remaining - early) {
                        continue;
                    }
                    let accept = stand_in_filter(b, end, turn, other);
                    let short = |l: i32| i64::from(l) <= remaining - early;
                    let fit = Fit {
                        fits: Some(&short),
                        prefer_ms: Some(remaining),
                        strict,
                        accept,
                        ..Fit::default()
                    };
                    let o = self.pick_fitting(b, end.sources[other].source, slot, fit);
                    if o.success() {
                        return Some((o, other));
                    }
                }
            }
        }
        if remaining <= FILL_LATE_MS {
            return None;
        }
        let fit = Fit {
            prefer_ms: Some(remaining + FILL_LATE_MS / 2),
            ..Fit::default()
        };
        Some((self.pick_fitting(b, src, slot, fit), index))
    }

    /// Un element qui finit dans la fenetre : de la source du tour, sinon d'une autre source du bloc, dans ce qu'elle peut fournir sans casser l'alternance
    /// ([`stand_in_filter`]) ; `None` s'il n'y en a pas. Un titre qui aurait fini mais a ete refuse est note (`Turn::refused`).
    fn finish_any(
        &mut self,
        b: &Build,
        end: &mut FillEnd,
        turn: &mut Turn,
        strict: bool,
        oldest_share: Option<f64>,
    ) -> Option<(PickOutcome, usize)> {
        let (remaining, early) = (turn.remaining, end.early_ms);
        for i in std::iter::once(turn.index).chain(end.others(turn.index)) {
            let stats = &b.sources[end.stats(i)];
            if stats
                .lengths
                .is_none_or(|r| r.max < remaining - early || r.min > remaining + FILL_LATE_MS)
            {
                continue;
            }
            let accept = stand_in_filter(b, end, turn, i);
            // De preference 0 a 10 s apres la cible.
            let late = |l: i32| i64::from(l) >= remaining && i64::from(l) <= remaining + FILL_LATE_MS;
            let just_before = |l: i32| i64::from(l) >= remaining - early && i64::from(l) < remaining;
            let fit = |fits| Fit {
                fits: Some(fits),
                strict,
                oldest_share,
                accept,
                ..Fit::default()
            };
            let mut o = self.pick_fitting(b, end.sources[i].source, turn.slot, fit(&late));
            if !o.success() && early > 0 {
                o = self.pick_fitting(b, end.sources[i].source, turn.slot, fit(&just_before));
            }
            if o.success() {
                return Some((o, i));
            }
            if accept.is_some() && any_in(&stats.titles, remaining - early, remaining + FILL_LATE_MS) {
                turn.refused = true;
            }
        }
        None
    }

    /// Durees d'une source pendant l'heure : son indice dans le cache de l'heure.
    fn stats(&mut self, b: &mut Build, src: &PickSource) -> usize {
        if let Some(known) = b.sources.iter().position(|s| s.source == *src) {
            return known;
        }
        let local = b.plan.hour_start_utc.in_zone(self.ctx.time_zone);
        let mut every = Vec::new();
        let mut titles = Vec::new();
        for c in self.ctx.catalog.matching(src).filter(|c| !c.is_missing && c.is_available_at(local)) {
            every.push(c.air_length_ms);
            if c.air_length_ms > 0 && !is_imaging_item(c) {
                titles.push(c.air_length_ms);
            }
        }
        every.sort_unstable();
        titles.sort_unstable();
        titles.dedup();
        let median = every.get(every.len() / 2).copied().unwrap_or(0);
        let mut lengths = every.split_off(every.partition_point(|l| *l <= 0));
        let range = (!lengths.is_empty()).then(|| {
            let last = lengths.len() - 1;
            let at = |i: usize| i64::from(lengths[i]);
            Lengths {
                min: at(0),
                max: at(last),
                low: at((last as f64 * 0.10) as usize),
                high: at((last as f64 * 0.90).ceil() as usize),
            }
        });
        lengths.dedup();
        b.sources.push(SourceStats {
            source: src.clone(),
            lengths: range,
            imaging: (titles.is_empty() && !lengths.is_empty()).then_some(lengths),
            titles,
            median,
        });
        b.sources.len() - 1
    }

    /// Temps que les creneaux suivant un remplissage occuperont avant le prochain repere (ou la fin de l'heure) : elements fixes (leur temps d'antenne),
    /// extraits a venir (duree nominale), tirages et blocs de sequence (temps d'antenne median de leur source). Le remplissage s'arrete d'autant plus tot pour
    /// que l'heure, eux compris, finisse dans la fenetre.
    fn reserve_after(&mut self, b: &mut Build, slots: &[ClockSlot], index: usize, grid_template: Option<&Arc<MusicTemplate>>) -> i64 {
        let mut reserve = 0;
        for s in &slots[index + 1..] {
            if matches!(s.kind, ClockSlotKind::Marker | ClockSlotKind::Fill) || s.timing != 0 {
                break;
            }
            reserve += match s.kind {
                // Ecran recopie apres le remplissage : ses lignes comptent dans l'heure.
                ClockSlotKind::ListInsert => s
                    .log_list_id
                    .and_then(|id| b.integrable.get(&id))
                    .map_or(0, |screen| screen.air_ms().into()),
                ClockSlotKind::Item => {
                    let item = s.media_item_id.and_then(|id| self.ctx.catalog.by_id(id));
                    item.filter(|c| !c.is_missing).map_or(0, |c| c.air_length_ms.into())
                }
                ClockSlotKind::AutoHook => i64::from(hook_count(s) * HOOK_NOMINAL_MS),
                // Voix a enregistrer : sa duree nominale compte dans l'heure.
                ClockSlotKind::VoiceTrack if b.log_list_id == LogListDto::MAIN_ID => voice_slot_rules::nominal(s.duration_ms).into(),
                ClockSlotKind::Pick => self.median(b, &s.source),
                ClockSlotKind::Template => {
                    let own = s.music_template_id.map(|id| self.ctx.templates.get(&id).cloned());
                    let template = own.as_ref().map_or(grid_template, Option::as_ref);
                    let sources = template.map(|t| block_slots(t, s.block)).unwrap_or_default();
                    sources.iter().map(|ts| self.median(b, &ts.source)).sum()
                }
                _ => 0,
            };
        }
        reserve
    }

    fn median(&mut self, b: &mut Build, src: &PickSource) -> i64 {
        let stats = self.stats(b, src);
        b.sources[stats].median.into()
    }

    /// Tirage contraint sur le temps d'antenne (fin de remplissage).
    fn pick_fitting(&mut self, b: &Build, source: &PickSource, slot: &ClockSlot, fit: Fit) -> PickOutcome {
        self.pick_with(b, source, slot, |req| PickRequest {
            prefer_air_length_ms: fit.prefer_ms.map(saturate),
            air_length_ok: fit.fits,
            max_relax_level: fit.strict.then_some(0),
            oldest_share: fit.oldest_share,
            accept: fit.accept,
            ..req
        })
    }
}

/// Alternance de la sequence (complement ADR-0011 du 2026-11-17) : ce que la source `other` peut fournir a la place de la source du tour pour ajuster la fin.
/// `None` = tout, comme avant : tour d'un titre (un autre titre ou un jingle ne colle jamais deux titres), source du tour qui n'est pas de l'habillage court, ou
/// habillage qui ne laisserait aucune fin possible dans la fenetre ([`keep_possible`] : on revient alors au comportement d'avant plutot que de deborder). Sinon,
/// seulement son habillage court ([`is_imaging_item`]) : un titre a la place du jingle suivrait le titre d'avant et precederait celui du tour suivant. Une source
/// mixte peut ainsi encore fournir un jingle. Une sequence sans habillage ne rencontre jamais de tour d'habillage : son tirage ne change pas.
fn stand_in_filter(b: &Build, end: &mut FillEnd, turn: &Turn, other: usize) -> Option<fn(&Candidate) -> bool> {
    let imaging = |i: usize| b.sources[end.stats(i)].imaging.is_some();
    if turn.allow_titles || other == turn.index || !imaging(turn.index) || imaging(other) {
        return None;
    }
    keep_possible(b, end, turn).then_some(is_imaging_item as fn(&Candidate) -> bool)
}

/// Garder l'habillage du tour laisse-t-il une fin possible dans la fenetre ? Vrai si un de ses elements finit le bloc seul, ou si, apres lui, un element du bloc qui
/// n'est pas de l'habillage court (le tour de titre suivant peut prendre n'importe quelle source du bloc) finit dans la fenetre. Mesure sur les durees ; les regles
/// de rotation se jugent au tirage.
fn keep_possible(b: &Build, end: &mut FillEnd, turn: &Turn) -> bool {
    let (early, remaining) = (end.early_ms, turn.remaining);
    let own = b.sources[end.stats(turn.index)].imaging.as_deref().unwrap_or_default();
    let titles = title_lengths(b, end);
    own.iter().map(|l| i64::from(*l)).any(|l| {
        (l >= remaining - early && l <= remaining + FILL_LATE_MS)
            || (turn.picks_left > 1 && any_in(titles, remaining - l - early, remaining - l + FILL_LATE_MS))
    })
}

fn title_lengths<'a>(b: &Build, end: &'a mut FillEnd) -> &'a [i32] {
    let sources = &end.sources;
    end.title_lengths.get_or_insert_with(|| {
        let mut all: Vec<i32> = sources.iter().flat_map(|s| &b.sources[s.stats].titles).copied().collect();
        all.sort_unstable();
        all.dedup();
        all
    })
}

/// Un temps d'antenne de la liste triee tombe-t-il entre `lo` et `hi` ?
fn any_in(sorted: &[i32], lo: i64, hi: i64) -> bool {
    sorted
        .get(sorted.partition_point(|l| i64::from(*l) < lo))
        .is_some_and(|l| i64::from(*l) <= hi)
}

/// Vrai si les sources suivantes du cycle (a partir de `position`, au plus `picks` titres) peuvent couvrir `rest` en finissant dans la fenetre. Estimation prudente
/// par les temps d'antenne usuels de chaque source (1er et 9e deciles) : une somme de n titres couvre tout l'intervalle entre ses bornes.
fn reachable(b: &Build, end: &FillEnd, position: usize, rest: i64, picks: i32) -> bool {
    let (mut lo, mut hi) = (0, 0);
    for k in 0..picks.min(HORIZON) as usize {
        let Some(r) = b.sources[end.stats(position + k)].lengths else {
            return false;
        };
        lo += r.low;
        hi += r.high;
        if rest >= lo - FILL_LATE_MS && rest <= hi + end.early_ms {
            return true;
        }
        if rest < lo - FILL_LATE_MS {
            return false;
        }
    }
    picks > HORIZON // loin de la fin : la couverture est continue
}

/// Titres regardes d'avance par [`reachable`] et [`continuous_from`].
const HORIZON: i32 = 12;

/// Reste a partir duquel tout est atteignable par les sources suivantes du cycle (les intervalles de [`reachable`] se recouvrent de proche en proche) ; `None` si ce
/// n'est jamais le cas en 12 titres (sources vides, plafond).
fn continuous_from(b: &Build, end: &FillEnd, position: usize, picks: i32) -> Option<i64> {
    // Avec un plafond de titres (`max_items`), la couverture s'arrete au dernier intervalle : jamais continue, chaque tirage se choisit.
    if picks <= HORIZON {
        return None;
    }
    let (mut l, mut h) = (0, 0);
    let mut bounds = Vec::with_capacity(HORIZON as usize);
    for k in 0..HORIZON as usize {
        let r = b.sources[end.stats(position + k)].lengths?;
        l += r.low;
        h += r.high;
        bounds.push((l - FILL_LATE_MS, h + end.early_ms));
    }
    // Premier rang a partir duquel chaque intervalle touche le suivant.
    let mut from = bounds.len() - 1;
    while from > 0 && bounds[from].0 <= bounds[from - 1].1 {
        from -= 1;
    }
    Some(bounds[from].0)
}
