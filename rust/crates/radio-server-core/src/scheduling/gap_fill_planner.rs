//! Porte de `GapFillPlanner.cs`.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use radio_audio::TimeSpan;
use radio_automation::DateTimeSpans;
use radio_contracts::{DateTime, TimeZone};
use radio_server_data::{Clock, MusicTemplate, PickSource, RotationRules};

use super::catalog::{Candidate, MediaCatalog};
use super::dotnet::DotnetRandom;
use super::log_generator::Templates;
use super::rotation_selector::{CategoryRules, MAX_RELAX_LEVEL, PickRequest, RotationSelector};
use super::separation_index::SeparationIndex;

/// Rotation d'une station autour d'un instant ([`SchedulingService::load_rotation`](super::SchedulingService::load_rotation)) : catalogue, historique des passages
/// (as-run, log planifie, playlist en attente), regles de la station et des categories, fuseau, horloge et sequence de l'heure.
pub struct RotationSnapshot {
    pub catalog: MediaCatalog,
    pub history: SeparationIndex,
    pub rules: RotationRules,
    pub category_rules: CategoryRules,
    pub time_zone: TimeZone,
    pub hour_clock: Option<Arc<Clock>>,
    pub hour_template: Option<Arc<MusicTemplate>>,
    pub templates: Templates,
}

/// Une source de remplissage : ses candidats, deja filtres (type, categories, duree, lignes en attente), et son nom au journal (« catégorie COMBLAGES », « musique
/// de l'heure : NOUVEAUTES / ROTATION », « toute la musique »).
#[derive(Debug)]
pub struct FillSource {
    label: String,
    /// Catalogue de toute la source, dans l'ordre du moins recemment diffuse.
    all: MediaCatalog,
}

impl FillSource {
    pub fn new(label: impl Into<String>, candidates: Vec<Arc<Candidate>>) -> Self {
        FillSource {
            label: label.into(),
            all: MediaCatalog::new(candidates),
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn candidates(&self) -> &[Arc<Candidate>] {
        self.all.items()
    }

    pub fn is_empty(&self) -> bool {
        self.all.count() == 0
    }

    /// Catalogue des seuls candidats d'au moins `min_ms` de temps d'antenne (ceux qui couvrent le reste du trou).
    fn covering(&self, min_ms: i32) -> MediaCatalog {
        MediaCatalog::new(self.candidates().iter().filter(|c| c.air_length_ms >= min_ms).cloned())
    }
}

impl fmt::Display for FillSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.label, self.all.count())
    }
}

/// Un element retenu : le candidat, le nom de sa source, le palier d'assouplissement et les regles enfreintes (`None` = aucune).
#[derive(Debug, Clone)]
pub struct FillPick {
    pub item: Arc<Candidate>,
    pub source: String,
    pub relax_level: i32,
    pub violations: Option<String>,
}

/// Suite retenue : les elements dans l'ordre, leur temps d'antenne total, et si le trou demande est couvert.
#[derive(Debug, Clone)]
pub struct FillPlan {
    pub items: Vec<FillPick>,
    pub total: TimeSpan,
    pub covers: bool,
}

impl FillPlan {
    fn new(items: Vec<FillPick>, covers: bool) -> Self {
        let total = items.iter().map(|i| i64::from(i.item.air_length_ms)).sum();
        FillPlan {
            items,
            total: TimeSpan::from_millis(total),
            covers,
        }
    }

    /// Les sources effectivement utilisees, dans l'ordre : « catégorie COMBLAGES + toute la musique ».
    pub fn source_label(&self) -> String {
        let mut labels: Vec<&str> = Vec::new();
        for i in &self.items {
            if !labels.contains(&i.source.as_str()) {
                labels.push(&i.source);
            }
        }
        labels.join(" + ")
    }
}

/// Un trou (ou un reste de trou) plus court passe d'abord par les categories de comblage courtes.
pub const SHORT_GAP_LIMIT: TimeSpan = TimeSpan::from_secs(60);

/// Jamais plus d'elements dans une suite (un trou d'une heure de titres de 2 min en demande 30).
pub const MAX_ITEMS: usize = 40;

/// En dessous, le moteur accepte le silence.
const DEFAULT_MINIMUM: TimeSpan = TimeSpan::from_secs(3);

/// Choix des bouche-trous avant une heure fixe et des elements de secours apres un silence (complements ADR-0011 et ADR-0015 du 2026-09-29). Pur : aucune base. Le
/// tirage est celui de la programmation ([`RotationSelector`] : separations piste / titre / artiste / album, penalites, paliers d'assouplissement), applique a des
/// sources deja filtrees par l'appelant. Pour un trou : a chaque pas, dans l'ordre des sources, le plus court qui couvre le reste (tirage « au plus pres » de la duree
/// restante parmi les moins penalises), sinon un element de la source (enchainement), jusqu'a couvrir le trou ; le reste de moins de 60 s passe d'abord par les
/// sources courtes (comblages). Le dernier palier (toutes les regles ignorees) n'est accepte que sur la derniere source (mieux qu'un silence).
pub struct GapFillPlanner {
    pub history: SeparationIndex,
    rules: RotationRules,
    category_rules: CategoryRules,
    tz: TimeZone,
    rng: DotnetRandom,
}

/// Instant et element precedent d'un tirage.
#[derive(Clone, Copy)]
struct At<'a> {
    utc: DateTime,
    previous: Option<&'a Candidate>,
}

impl GapFillPlanner {
    pub fn new(history: SeparationIndex, rules: RotationRules) -> Self {
        GapFillPlanner {
            history,
            rules,
            category_rules: HashMap::new(),
            tz: TimeZone::UTC,
            rng: DotnetRandom::shared(),
        }
    }

    pub fn with_category_rules(self, category_rules: CategoryRules) -> Self {
        GapFillPlanner { category_rules, ..self }
    }

    pub fn with_time_zone(self, tz: TimeZone) -> Self {
        GapFillPlanner { tz, ..self }
    }

    pub fn with_rng(self, rng: DotnetRandom) -> Self {
        GapFillPlanner { rng, ..self }
    }

    /// Suite qui couvre `gap` a partir de `start_utc`. Sources courtes pour un reste de moins de 60 s, puis sources longues dans l'ordre. S'arrete quand le reste passe
    /// sous `minimum` (3 s par defaut) ou quand plus rien n'est tirable (suite partielle : le moteur redemandera). Chaque element retenu est inscrit dans l'historique :
    /// la suite respecte ses propres separations.
    pub fn plan_gap(
        &mut self,
        gap: TimeSpan,
        start_utc: DateTime,
        short_sources: &mut [FillSource],
        long_sources: &mut [FillSource],
        previous: Option<Arc<Candidate>>,
        minimum: Option<TimeSpan>,
    ) -> FillPlan {
        let minimum = minimum.unwrap_or(DEFAULT_MINIMUM);
        let mut items: Vec<FillPick> = Vec::new();
        let mut remaining = gap;
        let mut at = start_utc;
        let mut previous = previous;
        let mut sources: Vec<&mut FillSource> = short_sources.iter_mut().filter(|s| !s.is_empty()).collect();
        let long_from = sources.len();
        sources.extend(long_sources.iter_mut().filter(|s| !s.is_empty()));
        while remaining >= minimum && items.len() < MAX_ITEMS {
            let from = if remaining < SHORT_GAP_LIMIT { 0 } else { long_from };
            let now = At {
                utc: at,
                previous: previous.as_deref(),
            };
            let Some(pick) = self.pick_covering(&mut sources[from..], remaining, now) else {
                break;
            };
            self.history.record(&pick.item, at);
            let length = TimeSpan::from_millis(pick.item.air_length_ms.into());
            remaining -= length;
            at = at.plus(length);
            previous = Some(pick.item.clone());
            items.push(pick);
        }
        FillPlan::new(items, remaining < minimum)
    }

    /// Elements de secours apres un silence : `count` tirages dans l'ordre des sources (la premiere qui donne un element dans les regles), enchaines a partir de
    /// `start_utc`. Moins d'elements si les sources s'epuisent.
    pub fn plan_emergency(
        &mut self,
        count: usize,
        start_utc: DateTime,
        sources: &mut [FillSource],
        previous: Option<Arc<Candidate>>,
    ) -> FillPlan {
        let mut items: Vec<FillPick> = Vec::new();
        let mut at = start_utc;
        let mut previous = previous;
        let mut usable: Vec<&mut FillSource> = sources.iter_mut().filter(|s| !s.is_empty()).collect();
        let last = usable.len().saturating_sub(1);
        while items.len() < count.min(MAX_ITEMS) {
            let now = At {
                utc: at,
                previous: previous.as_deref(),
            };
            let Some(pick) = usable
                .iter_mut()
                .enumerate()
                .find_map(|(i, s)| self.pick(&s.label, &mut s.all, None, now, i == last))
            else {
                break;
            };
            self.history.record(&pick.item, at);
            at = at.plus(TimeSpan::from_millis(pick.item.air_length_ms.into()));
            previous = Some(pick.item.clone());
            items.push(pick);
        }
        let covers = items.len() >= count;
        FillPlan::new(items, covers)
    }

    /// Premiere source (dans l'ordre) qui donne un element : le plus court qui couvre le reste, sinon un element a enchainer.
    fn pick_covering(&mut self, sources: &mut [&mut FillSource], remaining: TimeSpan, at: At) -> Option<FillPick> {
        let remaining_ms = remaining.total_milliseconds().ceil().min(i32::MAX.into()) as i32;
        let last = sources.len().saturating_sub(1);
        sources.iter_mut().enumerate().find_map(|(i, s)| {
            // Au plus juste : parmi ceux qui couvrent le reste, le tirage prend le plus proche de la duree restante (coupe minimale au top). Rien ne couvre (ou rien
            // dans les regles) : un element de la source, le reste sera comble au pas suivant.
            self.pick(&s.label, &mut s.covering(remaining_ms), Some(remaining_ms), at, i == last)
                .or_else(|| self.pick(&s.label, &mut s.all, None, at, i == last))
        })
    }

    fn pick(&mut self, label: &str, catalog: &mut MediaCatalog, prefer_ms: Option<i32>, at: At, last_resort: bool) -> Option<FillPick> {
        if catalog.count() == 0 {
            return None;
        }
        let everything = PickSource::default();
        let o = RotationSelector {
            catalog,
            history: &self.history,
            rules: &self.rules,
            category_rules: &self.category_rules,
            rng: &mut self.rng,
        }
        .pick(&PickRequest {
            previous: at.previous,
            previous_music: at.previous,
            prefer_air_length_ms: prefer_ms,
            ..PickRequest::new(&everything, at.utc, at.utc.in_zone(self.tz))
        });
        // Toutes les regles ignorees (meme fichier tout juste passe...) : seulement sur la derniere source, plutot qu'un silence.
        if o.relax_level >= MAX_RELAX_LEVEL && !last_resort {
            return None;
        }
        Some(FillPick {
            item: o.item?,
            source: label.to_owned(),
            relax_level: o.relax_level,
            violations: o.violations,
        })
    }
}
