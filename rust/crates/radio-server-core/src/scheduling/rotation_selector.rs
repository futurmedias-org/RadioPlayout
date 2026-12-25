//! Porte de `RotationSelector.cs`.

use std::collections::HashMap;
use std::sync::Arc;

use radio_audio::TimeSpan;
use radio_contracts::{DateTime, ScheduleConflictKind, text};
use radio_server_data::{CategoryRule, PickSource, RotationRules};

use super::catalog::{Candidate, MediaCatalog};
use super::dotnet::{self, DotnetRandom};
use super::separation_index::SeparationIndex;

pub type CategoryRules = HashMap<i32, CategoryRule>;

/// Demande de choix : source, instant (UTC et local), contrainte de duree, element precedent, compteurs de l'heure.
#[derive(Clone, Copy)]
pub struct PickRequest<'a> {
    pub source: &'a PickSource,
    pub at_utc: DateTime,
    pub at_local: DateTime,
    pub max_air_length_ms: Option<i32>,
    pub previous: Option<&'a Candidate>,
    pub hour_category_counts: Option<&'a HashMap<i32, i32>>,
    pub exclude_item_id: Option<i64>,
    /// Si renseigne, on choisit dans la fenetre l'element dont le temps d'antenne est le plus proche (au lieu du hasard) : fin de remplissage.
    pub prefer_air_length_ms: Option<i32>,
    /// Dernier titre musical place (l'habillage intercale ne remet pas le flux d'energie a zero). `None` = `previous`.
    pub previous_music: Option<&'a Candidate>,
    /// Filtre dur sur le temps d'antenne (ms) : fin de remplissage dans la fenetre de l'heure (`None` = aucune contrainte).
    pub air_length_ok: Option<&'a dyn Fn(i32) -> bool>,
    /// Palier d'assouplissement maximal (`None` = jusqu'au dernier) : 0 = regles respectees ou rien (tentative de fin exacte).
    pub max_relax_level: Option<i32>,
    /// Part du bassin ou tirer, du moins recemment diffuse au plus recent (`None` = tout le bassin) : une fin de remplissage ne reprend pas un titre qui
    /// vient de passer parce que sa duree tombe juste.
    pub oldest_share: Option<f64>,
    /// Filtre dur sur l'element (`None` = aucun) : au tour d'un habillage, une autre source du bloc ne fournit que de l'habillage.
    pub accept: Option<fn(&Candidate) -> bool>,
}

impl<'a> PickRequest<'a> {
    pub fn new(source: &'a PickSource, at_utc: DateTime, at_local: DateTime) -> Self {
        PickRequest {
            source,
            at_utc,
            at_local,
            max_air_length_ms: None,
            previous: None,
            hour_category_counts: None,
            exclude_item_id: None,
            prefer_air_length_ms: None,
            previous_music: None,
            air_length_ok: None,
            max_relax_level: None,
            oldest_share: None,
            accept: None,
        }
    }

    fn hard_ok(&self, c: &Candidate) -> bool {
        !c.is_missing
            && self.exclude_item_id != Some(c.id)
            && self.max_air_length_ms.is_none_or(|max| c.air_length_ms <= max)
            && self.air_length_ok.is_none_or(|ok| ok(c.air_length_ms))
            && self.accept.is_none_or(|accept| accept(c))
            && c.is_available_at(self.at_local)
    }

    /// Deux titres lents de suite, le precedent etant le dernier titre musical.
    fn slow_after_slow(&self, c: &Candidate, rules: &RotationRules) -> bool {
        rules.no_consecutive_slow
            && self
                .previous_music
                .or(self.previous)
                .is_some_and(|p| p.is_slow(rules.slow_energy_max))
            && c.is_slow(rules.slow_energy_max)
    }
}

/// Resultat d'un choix : l'element, le niveau d'assouplissement (0 = budget de penalite normal), la penalite de l'element retenu (0 = toutes les regles
/// respectees), le detail des regles enfreintes en mots d'operateur (`violations`) et en chiffres (`detail` : fenetres, penalites), ou l'echec explique
/// (`failure`, phrase lisible) et sa nature (`failure_kind` : source vide ou aucun candidat). `eligible` : candidats eligibles au palier retenu.
#[derive(Debug, Clone, Default)]
pub struct PickOutcome {
    pub item: Option<Arc<Candidate>>,
    pub relax_level: i32,
    pub relaxed_rules: Option<&'static str>,
    pub failure: Option<String>,
    pub eligible: usize,
    pub penalty: f64,
    pub violations: Option<String>,
    pub detail: Option<String>,
    pub failure_kind: Option<ScheduleConflictKind>,
}

impl PickOutcome {
    pub fn success(&self) -> bool {
        self.item.is_some()
    }

    /// Un element impose, sans tirage.
    pub fn imposed(item: Arc<Candidate>) -> Self {
        PickOutcome {
            item: Some(item),
            eligible: 1,
            ..Self::default()
        }
    }
}

/// Penalites par regle d'un candidat ; le total sert au tri, le residu (apres les tolerances du palier) a l'eligibilite.
struct Scored {
    item: Arc<Candidate>,
    track: f64,
    title: f64,
    artist: f64,
    album: f64,
    energy: f64,
    capped: bool,
    budget: f64,
}

impl Scored {
    fn penalty(&self) -> f64 {
        self.track + self.title + self.artist + self.album + self.energy
    }
}

/// Une regle enfreinte par un candidat : en mots pour l'operateur, en chiffres pour le detail technique.
struct Violation {
    human: String,
    technical: String,
}

/// Fenetres de separation d'un candidat (minutes).
struct Windows {
    track: i32,
    title: i32,
    artist: i32,
    album: i32,
}

/// Selecteur de rotation par penalites (ADR-0027, comme mAirList) : parmi les candidats de la source (filtres durs : dayparts, dates, duree maximale,
/// jamais deux fois le meme element de suite), chaque regle enfreinte coute une penalite graduee (plus le passage precedent est proche, plus elle est
/// forte) ; un candidat est eligible si sa penalite totale tient dans le budget (MaxPenalty de la categorie ou de la station, 0 = regles dures). Si
/// personne ne tient dans le budget, il est eleve par paliers documentes ; chaque palier utilise est remonte comme conflit par l'appelant. Le tirage se
/// fait au hasard parmi les N % les moins penalises puis les moins recemment diffuses. Deterministe a graine egale.
pub struct RotationSelector<'a> {
    pub catalog: &'a mut MediaCatalog,
    pub history: &'a SeparationIndex,
    pub rules: &'a RotationRules,
    pub category_rules: &'a CategoryRules,
    pub rng: &'a mut DotnetRandom,
}

pub const MAX_RELAX_LEVEL: i32 = 5;

const NO_RULE_BROKEN: &str = "aucune règle enfreinte";

impl RotationSelector<'_> {
    /// Tolerance par regle accordee par palier (les regles les moins graves d'abord, la piste jamais avant le dernier palier) : ce qui depasse la
    /// tolerance de chaque regle doit tenir dans le budget MaxPenalty. Palier 3 = artiste tolere a partir de la moitie de la fenetre, palier 4 = artiste
    /// au quart et titre a la moitie (memes paliers que l'echelle historique).
    fn residual(&self, s: &Scored, level: i32) -> f64 {
        if level >= MAX_RELAX_LEVEL {
            return 0.0;
        }
        let energy = if level >= 1 { 0.0 } else { s.energy };
        let album = if level >= 2 { 0.0 } else { s.album };
        let tolerated = |value: f64, penalty: i32, share: f64| (value - f64::from(penalty) * share).max(0.0);
        let artist = match level {
            3 => tolerated(s.artist, self.rules.artist_penalty, 0.5),
            4 => tolerated(s.artist, self.rules.artist_penalty, 0.75),
            _ => s.artist,
        };
        let title = if level >= 4 {
            tolerated(s.title, self.rules.title_penalty, 0.5)
        } else {
            s.title
        };
        s.track + title + artist + album + energy
    }

    pub fn pick(&mut self, req: &PickRequest) -> PickOutcome {
        let pool = self.catalog.pool_size(req.source);
        if pool == 0 {
            return PickOutcome {
                failure: Some(format!(
                    "{} ne contient aucun titre actif.",
                    capitalize(&self.catalog.describe(req.source))
                )),
                detail: Some(format!("source : {} · bassin 0", req.source)),
                failure_kind: Some(ScheduleConflictKind::EmptySource),
                ..PickOutcome::default()
            };
        }
        let window = ((pool as f64 * f64::from(self.rules.random_window_percent.clamp(1, 100)) / 100.0).ceil() as usize).max(1);

        // Un passage : filtres durs, penalite de chacun (le catalogue rend les candidats du moins recemment diffuse au plus recent).
        let oldest = req
            .oldest_share
            .map_or(usize::MAX, |share| ((pool as f64 * share.clamp(0.0, 1.0)).ceil() as usize).max(1));
        let possible: Vec<Arc<Candidate>> = self
            .catalog
            .matching(req.source)
            .take(oldest)
            .filter(|c| req.hard_ok(c))
            .cloned()
            .collect();
        let hard_eligible = possible.len();
        // Jamais le meme element deux fois de suite, quel que soit le palier (sauf bassin a un seul element).
        let scored: Vec<Scored> = possible
            .into_iter()
            .filter(|c| pool == 1 || req.previous.is_none_or(|p| p.id != c.id))
            .map(|c| self.score(c, req))
            .collect();

        let max_level = req.max_relax_level.unwrap_or(MAX_RELAX_LEVEL).clamp(0, MAX_RELAX_LEVEL);
        for level in 0..=max_level {
            // Plafond par heure : ignore seulement au dernier palier.
            let mut eligible: Vec<(f64, usize)> = scored
                .iter()
                .enumerate()
                .filter(|(_, s)| (!s.capped || level >= MAX_RELAX_LEVEL) && self.residual(s, level) <= s.budget + 1e-9)
                .map(|(order, s)| (s.penalty(), order))
                .collect();
            if eligible.is_empty() {
                continue;
            }
            // Les moins penalises d'abord, puis les moins recemment diffuses ; la fenetre aleatoire porte sur ce debut de liste.
            eligible.sort_unstable_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
            let take = window.min(eligible.len());
            let chosen = match req.prefer_air_length_ms {
                Some(prefer) => {
                    let distance = |i: usize| (i64::from(scored[eligible[i].1].item.air_length_ms) - i64::from(prefer)).abs();
                    (0..take).min_by_key(|i| distance(*i)).unwrap_or(0)
                }
                None => self.rng.next(take),
            };
            let pick = &scored[eligible[chosen].1];
            return self.outcome(pick, req, level, eligible.len(), pool);
        }
        self.failed(req, pool, hard_eligible, scored.is_empty())
    }

    fn outcome(&self, pick: &Scored, req: &PickRequest, level: i32, eligible: usize, pool: usize) -> PickOutcome {
        let penalty = pick.penalty();
        let explain = penalty > 0.0 || level >= MAX_RELAX_LEVEL;
        let violations = if explain { self.violations(&pick.item, req) } else { Vec::new() };
        let mut detail = format!(
            "palier {level}/{MAX_RELAX_LEVEL} · pénalité {} · budget {} · {eligible} éligible(s) sur {pool}",
            dotnet::fr_one_decimal(penalty),
            dotnet::fr_one_decimal(pick.budget)
        );
        if !violations.is_empty() {
            detail += " · ";
            detail += &technical(&violations);
        }
        PickOutcome {
            item: Some(pick.item.clone()),
            relax_level: level,
            relaxed_rules: (level > 0).then(|| describe_level(level)),
            failure: None,
            eligible,
            penalty,
            violations: explain.then(|| human(&violations)),
            detail: Some(detail),
            failure_kind: None,
        }
    }

    /// Echec : rien n'en est calcule sur le chemin chaud.
    fn failed(&self, req: &PickRequest, pool: usize, hard_eligible: usize, none_scored: bool) -> PickOutcome {
        let source = self.catalog.describe(req.source);
        let why = if hard_eligible == 0 {
            match req.max_air_length_ms {
                Some(max) => format!(
                    "Aucun titre de {source} ne tient dans les {} restantes à {} (masque de diffusion, dates de validité, durée).",
                    dotnet::fmt_ms(max.into()),
                    dotnet::hm(req.at_local)
                ),
                None => format!(
                    "Aucun titre de {source} n'est diffusable {} : tous sont exclus par leur masque de diffusion, leurs dates de validité ou un fichier manquant.",
                    day_at(req.at_local)
                ),
            }
        } else {
            match req.previous {
                Some(p) if none_scored => {
                    format!(
                        "Le seul titre disponible de {source} ({}) vient de passer : il ne peut pas repasser deux fois de suite.",
                        p.name()
                    )
                }
                _ => format!("Aucun titre de {source} ne respecte les règles, même toutes ignorées."),
            }
        };
        PickOutcome {
            relax_level: MAX_RELAX_LEVEL,
            failure: Some(why),
            detail: Some(format!(
                "source : {} · bassin {pool} · diffusables {hard_eligible} · tirage à {} (heure locale)",
                req.source,
                dotnet::hms(req.at_local)
            )),
            failure_kind: Some(ScheduleConflictKind::NoCandidate),
            ..PickOutcome::default()
        }
    }

    fn rule_for(&self, c: &Candidate) -> Option<&CategoryRule> {
        self.category_rules.get(&c.category_id?)
    }

    /// Fenetres de separation d'un candidat (minutes), surcharges de categorie comprises.
    fn windows(&self, c: &Candidate) -> Windows {
        let own = |f: fn(&CategoryRule) -> Option<i32>| self.rule_for(c).and_then(f);
        Windows {
            track: own(|r| r.track_separation_min).unwrap_or(self.rules.track_separation_min),
            title: own(|r| r.title_separation_min).unwrap_or(self.rules.title_separation_min),
            artist: own(|r| r.artist_separation_min).unwrap_or(self.rules.artist_separation_min),
            album: own(|r| r.album_separation_min).unwrap_or(self.rules.album_separation_min),
        }
    }

    /// Penalite graduee d'une separation : pleine si le passage est colle, nulle a la limite de la fenetre.
    fn graded(&self, key: &str, at_utc: DateTime, window_min: i32, penalty: i32) -> f64 {
        if window_min <= 0 || penalty <= 0 || key.is_empty() {
            return 0.0;
        }
        let Some(distance) = self.history.nearest_distance(key, at_utc) else {
            return 0.0;
        };
        let w = f64::from(window_min) * 60_000.0;
        let dist = distance.ticks() as f64 / TimeSpan::TICKS_PER_MILLISECOND as f64;
        if dist >= w { 0.0 } else { f64::from(penalty) * (w - dist) / w }
    }

    /// Plafond par heure de la categorie, s'il est deja atteint.
    fn cap_reached(&self, c: &Candidate, req: &PickRequest) -> Option<i32> {
        let max = self.rule_for(c)?.max_per_hour?;
        let placed = req.hour_category_counts?.get(&c.category_id?).copied().unwrap_or(0);
        (placed >= max).then_some(max)
    }

    /// Penalites par regle d'un candidat a cet instant et plafond par heure atteint (filtre a part, ignore seulement au dernier palier).
    fn score(&self, item: Arc<Candidate>, req: &PickRequest) -> Scored {
        let w = self.windows(&item);
        let r = self.rules;
        Scored {
            track: self.graded(&item.keys.item, req.at_utc, w.track, r.track_penalty),
            title: self.graded(&item.keys.title, req.at_utc, w.title, r.title_penalty),
            artist: self.graded(&item.keys.artist, req.at_utc, w.artist, r.artist_penalty),
            album: self.graded(&item.keys.album, req.at_utc, w.album, r.album_penalty),
            energy: if req.slow_after_slow(&item, r) {
                f64::from(r.energy_penalty)
            } else {
                0.0
            },
            capped: self.cap_reached(&item, req).is_some(),
            // MaxPenalty de sa categorie, sinon celui de la station (0 = regles dures).
            budget: f64::from(self.rule_for(&item).and_then(|r| r.max_penalty).unwrap_or(r.max_penalty).max(0)),
            item,
        }
    }

    /// Regles enfreintes par un candidat a cet instant, dans l'ordre piste, titre, artiste, album, energie, plafond.
    fn violations(&self, c: &Candidate, req: &PickRequest) -> Vec<Violation> {
        let w = self.windows(c);
        let r = self.rules;
        let rules = [
            ("même fichier", "piste", &c.keys.item, w.track, r.track_penalty),
            ("même titre", "titre", &c.keys.title, w.title, r.title_penalty),
            ("même artiste", "artiste", &c.keys.artist, w.artist, r.artist_penalty),
            ("même album", "album", &c.keys.album, w.album, r.album_penalty),
        ];
        let mut parts = Vec::new();
        for (human, technical, key, window, penalty) in rules {
            if window <= 0 || penalty <= 0 || key.is_empty() {
                continue;
            }
            let Some(offset) = self.history.nearest_offset(key, req.at_utc) else {
                continue;
            };
            let distance = (offset.ticks() as f64 / (60 * TimeSpan::TICKS_PER_SECOND) as f64).abs();
            let window = f64::from(window);
            if distance >= window {
                continue;
            }
            let when = if offset > TimeSpan::ZERO {
                format!("{} plus tard", minutes(distance))
            } else {
                format!("il y a {}", minutes(distance))
            };
            parts.push(Violation {
                human: format!("{human} {when} (minimum {})", minutes(window)),
                technical: format!(
                    "{technical} à {} min (fenêtre {window} min, pénalité {})",
                    distance.round_ties_even(),
                    dotnet::whole(f64::from(penalty) * (window - distance) / window)
                ),
            });
        }
        if req.slow_after_slow(c, r) {
            parts.push(Violation {
                human: "deux titres lents de suite".into(),
                technical: format!("deux lents de suite (pénalité {})", r.energy_penalty),
            });
        }
        if let Some(max) = self.cap_reached(c, req) {
            parts.push(Violation {
                human: format!("plafond de {max} par heure déjà atteint"),
                technical: format!("plafond de {max} par heure atteint"),
            });
        }
        parts
    }

    /// Regles enfreintes par un candidat, en mots d'operateur : « même artiste il y a 34 min (minimum 1 h) », « même titre 20 min plus tard (minimum 3 h) »,
    /// « deux titres lents de suite », « plafond de 2 par heure déjà atteint ». Rapport de generation, note de la ligne.
    pub fn explain(&self, c: &Candidate, req: &PickRequest) -> String {
        human(&self.violations(c, req))
    }

    /// Les memes regles en chiffres (fenetres et penalites) : detail technique du conflit, infobulle, support.
    pub fn explain_detail(&self, c: &Candidate, req: &PickRequest) -> String {
        technical(&self.violations(c, req))
    }
}

fn human(violations: &[Violation]) -> String {
    if violations.is_empty() {
        NO_RULE_BROKEN.to_owned()
    } else {
        join_fr(violations.iter().map(|v| v.human.as_str()))
    }
}

fn technical(violations: &[Violation]) -> String {
    if violations.is_empty() {
        NO_RULE_BROKEN.to_owned()
    } else {
        violations.iter().map(|v| v.technical.as_str()).collect::<Vec<_>>().join(", ")
    }
}

/// Palier d'assouplissement en mots d'operateur (note de la ligne, rapport). Jamais de symbole ni de numero de palier.
pub fn describe_level(level: i32) -> &'static str {
    match level {
        0 => "toutes les règles respectées",
        1 => "deux titres lents de suite acceptés",
        2 => "séparation album ignorée",
        3 => "séparation artiste réduite de moitié",
        4 => "séparations réduites : titre de moitié, artiste au quart",
        _ => "toutes les règles ignorées",
    }
}

/// Minutes en mots : « 34 min », « 1 h », « 1 h 30 », « moins d'une minute ».
pub fn minutes(minutes: f64) -> String {
    let m = minutes.round_ties_even() as i32;
    match (m / 60, m % 60) {
        _ if m < 1 => "moins d'une minute".to_owned(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, rest) => format!("{h} h {rest:02}"),
    }
}

/// « a, b et c » : enumeration a la francaise.
pub fn join_fr<T: AsRef<str>>(items: impl IntoIterator<Item = T>) -> String {
    let items: Vec<T> = items.into_iter().collect();
    match items.split_last() {
        None => String::new(),
        Some((last, [])) => last.as_ref().to_owned(),
        Some((last, head)) => {
            let head: Vec<&str> = head.iter().map(AsRef::as_ref).collect();
            format!("{} et {}", head.join(", "), last.as_ref())
        }
    }
}

/// « le lundi à 12:34 » en heure locale de la station.
pub fn day_at(local: DateTime) -> String {
    format!("le {} à {}", dotnet::day_name(local), dotnet::hm(local))
}

/// Premiere lettre en majuscule (debut de phrase).
pub fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => format!("{}{}", text::upper_char(first), chars.as_str()),
        None => String::new(),
    }
}
