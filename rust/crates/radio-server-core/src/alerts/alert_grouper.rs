//! Porte de `Alerts/AlertGrouper.cs`.

use chrono::TimeDelta;
use indexmap::{IndexMap, IndexSet};
use radio_contracts::DateTime;

use super::{AlertEventDefinition, AlertPhase, AlertSignal};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertNoticeKind {
    /// Premiere annonce d'un probleme.
    Opened,
    /// Probleme deja annonce, toujours la, avec du nouveau (autre sortie touchee, probleme qui oscille, nouveau signalement).
    Update,
    /// Fin du probleme.
    Recovered,
    /// Fait ponctuel ; [`AlertNotice::count`] dit combien depuis le dernier message.
    Occurred,
}

/// Un message a envoyer pour (station, evenement).
#[derive(Debug, Clone)]
pub struct AlertNotice {
    pub event: &'static AlertEventDefinition,
    pub kind: AlertNoticeKind,
    pub station_code: Option<String>,
    pub details: Vec<String>,
    /// Occurrences resumees par ce message.
    pub count: usize,
    pub since_utc: DateTime,
    pub at_utc: DateTime,
    /// Duree du probleme (message de fin).
    pub duration: Option<TimeDelta>,
    /// Pour une fin, le debut avait fait l'objet d'un message.
    pub was_announced: bool,
}

struct Entry {
    event: &'static AlertEventDefinition,
    station: Option<String>,
    /// Sujets en probleme a l'instant, avec leur detail.
    active: IndexMap<String, Option<String>>,
    /// Details des faits ponctuels depuis le dernier message.
    facts: Vec<String>,
    /// Debut de l'episode : premier probleme pas encore clos par un message de fin.
    episode_since: Option<DateTime>,
    /// Debut du probleme en cours (au moins un sujet actif).
    spell_since: Option<DateTime>,
    /// Plus aucun sujet actif depuis.
    clear_since: Option<DateTime>,
    /// Plus longue duree d'un probleme termine de l'episode.
    longest: TimeDelta,
    /// Fois ou le probleme a commence dans cet episode (oscillation).
    spells: usize,
    /// Signalements (ou faits) pas encore annonces.
    pending: usize,
    announced: bool,
    last_sent: Option<DateTime>,
    end_detail: Option<String>,
    last_activity: DateTime,
}

impl Entry {
    fn new(signal: &AlertSignal) -> Self {
        Entry {
            event: signal.event,
            station: signal.station_code.clone(),
            active: IndexMap::new(),
            facts: Vec::new(),
            episode_since: None,
            spell_since: None,
            clear_since: None,
            longest: TimeDelta::zero(),
            spells: 0,
            pending: 0,
            announced: false,
            last_sent: None,
            end_detail: None,
            last_activity: signal.at_utc,
        }
    }

    fn close_episode(&mut self) {
        self.active.clear();
        self.episode_since = None;
        self.spell_since = None;
        self.clear_since = None;
        self.longest = TimeDelta::zero();
        self.spells = 0;
        self.pending = 0;
        self.announced = false;
        self.end_detail = None;
    }

    fn details(&self) -> Vec<String> {
        let distinct: IndexSet<&String> = self.active.values().flatten().filter(|d| !d.is_empty()).collect();
        distinct.into_iter().take(MAX_DETAILS).cloned().collect()
    }

    fn notice(&self, kind: AlertNoticeKind, details: Vec<String>, count: usize, now: DateTime) -> AlertNotice {
        AlertNotice {
            event: self.event,
            kind,
            station_code: self.station.clone(),
            details,
            count,
            since_utc: self.episode_since.unwrap_or(now),
            at_utc: now,
            duration: None,
            was_announced: true,
        }
    }
}

const MAX_DETAILS: usize = 5;
const FORGET_AFTER: TimeDelta = TimeDelta::days(1);

/// Anti-spam d'un webhook (ADR-0053), un etat par (station, evenement), sans horloge propre : [`feed`](Self::feed) note ce qui arrive,
/// [`tick`](Self::tick) rend les messages a envoyer. Regles, avec D le delai de regroupement :
/// - la premiere annonce part au tour suivant, apres la confirmation du catalogue pour un probleme qui a une fin ; tout ce qui arrive dans le meme tour
///   est dans le meme message (dix sorties qui tombent ensemble font un seul message) ;
/// - un probleme bref et isole (sous sa confirmation) n'est jamais annonce, mais [`FLAP_THRESHOLD`](Self::FLAP_THRESHOLD) repetitions dans D le sont :
///   c'est un probleme qui oscille ;
/// - la fin d'un probleme annonce part apres une courte stabilisation ([`MAX_STABILIZATION`](Self::MAX_STABILIZATION), D au plus) : la fin d'un probleme
///   qui oscille ne part pas a chaque retour ;
/// - au plus une annonce (debut, nouveau, faits ponctuels) par D pour une meme cle ; le reste est compte et resume au message suivant.
///
/// Appele par la seule boucle de l'[`AlertHub`](super::AlertHub).
pub struct AlertGrouper {
    entries: IndexMap<(Option<String>, &'static str), Entry>,
    /// Delai de regroupement (D) ; modifiable a chaud.
    pub delay: TimeDelta,
}

impl AlertGrouper {
    pub const FLAP_THRESHOLD: usize = 3;
    pub const MAX_STABILIZATION: TimeDelta = TimeDelta::seconds(30);

    pub fn new(delay: TimeDelta) -> Self {
        AlertGrouper {
            entries: IndexMap::new(),
            delay,
        }
    }

    pub fn feed(&mut self, s: &AlertSignal) {
        let key = (s.station_code.clone(), s.event.key);
        if !self.entries.contains_key(&key) && matches!(s.phase, AlertPhase::Resolved | AlertPhase::Cancelled) {
            return; // fin sans debut connu ici : rien a dire
        }
        let e = self.entries.entry(key).or_insert_with(|| Entry::new(s));
        e.last_activity = s.at_utc;
        if !s.event.has_end() {
            if !matches!(s.phase, AlertPhase::Occurred | AlertPhase::Problem) {
                return;
            }
            if let Some(fact) = s.detail.as_ref().filter(|d| !d.is_empty())
                && e.facts.len() < MAX_DETAILS
                && !e.facts.contains(fact)
            {
                e.facts.push(fact.clone());
            }
            e.pending += 1;
            e.episode_since.get_or_insert(s.at_utc);
            return;
        }
        match s.phase {
            AlertPhase::Problem => {
                if e.active.is_empty() {
                    e.spell_since = Some(s.at_utc);
                    e.clear_since = None;
                    e.end_detail = None;
                    e.episode_since.get_or_insert(s.since_utc.unwrap_or(s.at_utc));
                    e.spells += 1;
                }
                e.active.insert(s.subject.clone(), s.detail.clone());
                e.pending += 1;
            }
            AlertPhase::Resolved => {
                if e.active.shift_remove(&s.subject).is_none() || !e.active.is_empty() {
                    return;
                }
                e.clear_since = Some(s.at_utc);
                if let Some(since) = e.spell_since.take() {
                    e.longest = e.longest.max(s.at_utc - since);
                }
                e.end_detail = s.detail.clone();
            }
            AlertPhase::Cancelled => {
                e.active.shift_remove(&s.subject);
                if e.active.is_empty() {
                    e.close_episode();
                }
            }
            AlertPhase::Occurred => {}
        }
    }

    pub fn tick(&mut self, now: DateTime) -> Vec<AlertNotice> {
        let mut notices = Vec::new();
        let delay = self.delay;
        self.entries.retain(|_, e| {
            if let Some(notice) = evaluate(e, now, delay) {
                notices.push(notice);
                e.last_sent = Some(now);
                return true;
            }
            let idle = e.active.is_empty() && e.clear_since.is_none() && e.pending == 0 && now - e.last_activity > FORGET_AFTER;
            !(idle && e.last_sent.is_none_or(|sent| now - sent > FORGET_AFTER))
        });
        notices
    }
}

fn evaluate(e: &mut Entry, now: DateTime, delay: TimeDelta) -> Option<AlertNotice> {
    let may_announce = e.last_sent.is_none_or(|last| now - last >= delay);
    if !e.event.has_end() {
        if e.pending == 0 || !may_announce {
            return None;
        }
        let facts = std::mem::take(&mut e.facts);
        let fact = e.notice(AlertNoticeKind::Occurred, facts, e.pending, now);
        e.pending = 0;
        e.episode_since = None;
        return Some(fact);
    }
    let confirm = e.event.confirm();
    if !e.active.is_empty() {
        if !e.announced {
            let confirmed = e.spell_since.is_some_and(|since| now - since >= confirm)
                || e.longest >= confirm
                || e.spells >= AlertGrouper::FLAP_THRESHOLD;
            if !confirmed || !may_announce {
                return None;
            }
            e.announced = true;
            e.pending = 0;
            return Some(e.notice(AlertNoticeKind::Opened, e.details(), e.spells, now));
        }
        if e.pending == 0 || !may_announce {
            return None;
        }
        let news = std::mem::take(&mut e.pending);
        return Some(e.notice(AlertNoticeKind::Update, e.details(), news, now));
    }
    let clear = e.clear_since?;
    if now - clear < delay.min(AlertGrouper::MAX_STABILIZATION) {
        return None;
    }
    if !e.announced && e.longest < confirm && e.spells < AlertGrouper::FLAP_THRESHOLD {
        // Bref et isole : rien a dire, mais il compte encore si un autre revient dans le delai (probleme qui oscille).
        if e.episode_since.is_some_and(|since| now - since >= delay) {
            e.close_episode();
        }
        return None;
    }
    if !e.announced && !may_announce {
        return None;
    }
    let since = e.episode_since.unwrap_or(clear);
    let details = e.end_detail.take().filter(|d| !d.is_empty()).into_iter().collect();
    let end = AlertNotice {
        since_utc: since,
        duration: Some(clear - since),
        was_announced: e.announced,
        ..e.notice(AlertNoticeKind::Recovered, details, e.spells, now)
    };
    e.close_episode();
    Some(end)
}
