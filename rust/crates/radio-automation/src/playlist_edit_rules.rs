//! Porte de `PlaylistEditRules.cs`.
//!
//! Gardes de l'edition en direct de la playlist d'antenne (complement ADR-0008 du 2026-11-15). Regle sans etat : le serveur l'applique aux commandes de la
//! telecommande (`AirCommands`), le poste a son studio local (`LocalAirController`). Partage par le serveur et le poste : il ne depend que de [`Playlist`], de
//! [`PlaylistEntry`] et du contrat.
//!
//! 1. Une ligne engagee par le moteur (deja partie, armee sur un player en fondu ou a quelques millisecondes de son enchainement), ou dont le depart estime tombe
//!    dans moins de [`IMMINENT_GUARD`], ne se retire, ne se saute ni ne se deplace, et rien ne passe plus devant elle.
//! 2. Une ligne a heure fixe (si le moteur tire les heures fixes) ou souple (si le moteur enchaine tout seul) ne se deplace pas : son heure decide de sa place.
//! 3. Un deplacement qui tomberait au milieu d'un ecran (lignes consecutives du meme [`PlaylistEntry::screen`]) est ramene au bord de l'ecran : avant lui en
//!    remontant, apres lui en descendant. Recalage, pas refus.
//! 4. Rien ne se glisse juste devant une heure fixe qui part dans moins de [`HARD_GUARD`].
//! 5. Insertion d'un operateur ([`evaluate_insert`]) : memes gardes, mais l'index est recale vers la fin (apres la ligne qui part, apres l'ecran, apres l'heure
//!    fixe imminente) au lieu d'un refus.
//! 6. Voice track pose entre deux lignes ([`bound_insert_refusal`]) : memes gardes que l'insertion, mais refus au lieu d'un recalage (la voix est liee a sa
//!    voisine).
//!
//! Une heure fixe ne compte que si le moteur la tirera vraiment ([`PlaylistEditContext::hard_times_fire`]) et qu'elle n'est pas depassee au-dela de sa tolerance (sa
//! duree, au moins 1 s : le moteur la saute alors). Une ligne « Commande » ne prend jamais l'antenne : elle ne decale pas l'estimation de la suite et ne fait pas
//! barriere.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use radio_audio::TimeSpan;
use radio_contracts::time::span_ticks;
use radio_contracts::{DateTime, loaded_hour_regeneration};

use crate::clock::DateTimeSpans;
use crate::playlist_model::{EntryRef, EntryTiming, Playlist, PlaylistEntry, PlaylistRow};

/// Geste d'operateur sur une ligne de la playlist d'antenne, en direct. Skip : « sauter le suivant » (le moteur le marque saute).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaylistEdit {
    Remove,
    Move,
    MakeNext,
    Skip,
}

/// Etat de l'antenne au moment du geste ([`AutomationEngine::edit_context`](crate::AutomationEngine::edit_context)).
#[derive(Clone)]
pub struct PlaylistEditContext {
    pub now_utc: DateTime,
    /// Temps avant le depart du suivant de la ligne a l'antenne (zero quand l'AUTO lance le suivant tout de suite), `None` si rien ne part tout seul.
    pub on_air_remaining: Option<TimeSpan>,
    /// Le suivant part tout seul (AUTO lancee, pas en pause).
    pub auto_chain: bool,
    /// Le moteur tirera les heures fixes (AUTO, ou ASSIST si l'option le dit, une fois l'antenne lancee) ; obligatoire : un appelant qui l'oublierait desactiverait
    /// sans le voir les gardes des heures fixes.
    pub hard_times_fire: bool,
    /// Ligne deja engagee par le moteur ([`AutomationEngine::is_committed`](crate::AutomationEngine::is_committed)), `None` = aucune. Appelee sous le verrou de la
    /// playlist.
    pub is_committed: Option<Arc<dyn Fn(i64) -> bool + Send + Sync>>,
}

impl PlaylistEditContext {
    /// Rien a l'antenne, rien d'engage, aucune heure fixe tiree : seules les regles de la liste s'appliquent (heure fixe, ecran).
    pub fn idle(now_utc: DateTime) -> Self {
        PlaylistEditContext {
            now_utc,
            on_air_remaining: None,
            auto_chain: false,
            hard_times_fire: false,
            is_committed: None,
        }
    }
}

impl fmt::Debug for PlaylistEditContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlaylistEditContext")
            .field("now_utc", &self.now_utc)
            .field("on_air_remaining", &self.on_air_remaining)
            .field("auto_chain", &self.auto_chain)
            .field("hard_times_fire", &self.hard_times_fire)
            .finish_non_exhaustive()
    }
}

/// Verdict d'un geste.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PlaylistEditVerdict {
    /// Phrase d'operateur (`None` = permis).
    pub refusal: Option<String>,
    /// Index de destination dans la liste sans la ligne deplacee (comme [`Playlist::move_to`]), eventuellement ramene au bord d'un ecran. -1 pour un retrait, un
    /// saut ou un refus.
    pub index: i32,
    /// Nom de l'ecran au bord duquel l'index a ete ramene.
    pub snapped: Option<String>,
    /// Insertion seulement : phrase d'operateur quand l'index demande a ete recale.
    pub moved: Option<String>,
}

impl PlaylistEditVerdict {
    pub fn allowed(&self) -> bool {
        self.refusal.is_none()
    }

    fn at(index: i32) -> Self {
        PlaylistEditVerdict { index, ..Self::default() }
    }

    fn refused(refusal: String) -> Self {
        PlaylistEditVerdict {
            refusal: Some(refusal),
            index: -1,
            ..Self::default()
        }
    }
}

/// Une ligne qui doit partir dans moins de ce delai ne bouge plus (meme garde que « Régénérer la suite »).
pub fn imminent_guard() -> TimeSpan {
    TimeSpan::from_ticks(span_ticks(loaded_hour_regeneration::IMMINENT_GUARD))
}

/// Rien ne se glisse juste devant une heure fixe qui part dans moins de ce delai (meme garde que « Régénérer la suite »).
pub const HARD_GUARD: TimeSpan = TimeSpan::from_secs(45);

/// Retard tolere d'une heure fixe avant que le moteur la saute : sa duree, au moins 1 s.
const MIN_LATE_GRACE: TimeSpan = TimeSpan::from_secs(1);

/// Phrase d'une ligne inconnue ou deja partie (celle des commandes d'antenne d'avant les gardes).
pub const GONE: &str = "élément introuvable ou déjà joué";

fn seconds(t: TimeSpan) -> i64 {
    t.ticks() / TimeSpan::TICKS_PER_SECOND
}

/// Ce que les regles lisent d'une ligne, releve en un seul acces.
struct Row {
    id: i64,
    title: String,
    screen: Option<String>,
    is_pending: bool,
    is_command: bool,
    timing: EntryTiming,
    fixed_time: Option<DateTime>,
    /// Depart d'une ligne a heure fixe, avance d'ancre comprise.
    hard_start: Option<DateTime>,
    air: TimeSpan,
}

impl Row {
    fn new(e: &PlaylistEntry) -> Self {
        Row {
            id: e.id,
            title: e.title.clone(),
            screen: e.screen.clone(),
            is_pending: e.is_pending(),
            is_command: e.is_command(),
            timing: e.timing,
            fixed_time: e.fixed_time_utc,
            hard_start: e.hard_start_utc().filter(|_| e.timing == EntryTiming::Hard),
            air: e.air_length(),
        }
    }

    /// Le moteur tirera cette heure fixe : heures fixes actives, et pas depassee au-dela de sa tolerance (sinon il la saute).
    fn fires(&self, hard_start: DateTime, ctx: &PlaylistEditContext) -> bool {
        ctx.hard_times_fire && ctx.now_utc.since(hard_start) <= self.air.max(MIN_LATE_GRACE)
    }

    /// Heure fixe tiree dans moins de [`HARD_GUARD`].
    fn is_imminent_hard(&self, ctx: &PlaylistEditContext) -> bool {
        self.hard_start
            .is_some_and(|hard| self.fires(hard, ctx) && hard.since(ctx.now_utc) < HARD_GUARD)
    }

    fn in_screen(&self, screen: &str) -> bool {
        self.screen.as_deref() == Some(screen)
    }
}

fn rows<E: PlaylistRow>(list: &[E]) -> Vec<Row> {
    list.iter().map(|e| e.read(Row::new)).collect()
}

/// Premiere ligne en attente, sinon la fin de la liste.
fn first_pending(rows: &[impl std::borrow::Borrow<Row>]) -> usize {
    rows.iter().position(|r| r.borrow().is_pending).unwrap_or(rows.len())
}

/// Index demande par un appelant, qui peut etre negatif ou au-dela de la fin.
fn clamp_index(index: i32, low: usize, high: usize) -> usize {
    usize::try_from(index).unwrap_or(0).clamp(low, high)
}

fn index_i32(index: usize) -> i32 {
    i32::try_from(index).unwrap_or(i32::MAX)
}

/// Ecran que l'index couperait en deux.
fn split_screen(rows: &[impl std::borrow::Borrow<Row>], dest: usize) -> Option<&str> {
    let before = rows.get(dest.checked_sub(1)?)?.borrow().screen.as_deref()?;
    rows.get(dest)?.borrow().in_screen(before).then_some(before)
}

/// Raison du refus en francais, ou `None` si le geste est permis. Pour un deplacement, voir [`evaluate`] (recalage).
pub fn refusal<E: PlaylistRow>(list: &[E], entry_id: i64, edit: PlaylistEdit, ctx: &PlaylistEditContext, to_index: i32) -> Option<String> {
    evaluate(list, entry_id, edit, ctx, to_index).refusal
}

/// Juge puis applique, sous le verrou de la playlist (aucune autre modification ne s'intercale) : retrait, deplacement ou « jouer ensuite » a l'index juge. Une
/// ligne inconnue ou deja partie est refusee avec [`GONE`]. [`PlaylistEdit::Skip`] est seulement juge (le saut passe par le moteur). `to_index` ne sert qu'au
/// deplacement.
pub fn apply(playlist: &Playlist, entry_id: i64, edit: PlaylistEdit, ctx: &PlaylistEditContext, to_index: i32) -> PlaylistEditVerdict {
    let verdict = playlist.with(|list| {
        let Some(at) = list.iter().position(|e| e.id() == entry_id).filter(|i| list[*i].is_pending()) else {
            return PlaylistEditVerdict::refused(GONE.to_owned());
        };
        let verdict = evaluate(list, entry_id, edit, ctx, to_index);
        if verdict.allowed() && edit != PlaylistEdit::Skip {
            let e = list.remove(at);
            if edit != PlaylistEdit::Remove {
                list.insert(clamp_index(verdict.index, 0, list.len()), e);
            }
        }
        verdict
    });
    if verdict.allowed() && edit != PlaylistEdit::Skip {
        playlist.touch();
    }
    verdict
}

/// Insertion d'un operateur (complement ADR-0008 du 2026-11-15, gardes de l'insertion) : l'index d'insertion, calcule par `to_index` sur la liste sous le verrou
/// (position « en tête », « ensuite », « à la fin »), est juge et la ligne inseree sans rien entre les deux ([`Playlist::insert_at`]). Jamais de refus : l'index est
/// recale (voir [`evaluate_insert`]). Retourne le verdict et la ligne inseree (identifiant attribue).
pub fn apply_insert(
    playlist: &Playlist,
    entry: impl Into<EntryRef>,
    to_index: impl FnOnce(&[EntryRef]) -> i32,
    ctx: &PlaylistEditContext,
) -> (PlaylistEditVerdict, EntryRef) {
    let mut verdict = PlaylistEditVerdict::default();
    let inserted = playlist
        .insert_at(entry, |list| {
            verdict = evaluate_insert(list, to_index(list), ctx);
            usize::try_from(verdict.index).ok()
        })
        .expect("l'index d'une insertion n'est jamais negatif");
    (verdict, inserted)
}

/// Ou inserer une ligne a l'index `to_index` (compte dans la liste entiere, comme [`Playlist::insert`]) : jamais avant la premiere ligne en attente, puis recale vers
/// la fin, jusqu'a ce que plus rien ne bouge :
///
/// - juste apres la derniere ligne engagee ou qui part dans moins de 20 s situee a l'index ou apres (rien ne s'insere devant elle) ;
/// - apres l'ecran quand l'index tombe au milieu d'un ecran (un ecran ne se coupe pas ; a son debut, l'index ne bouge pas) ;
/// - juste apres une heure fixe tiree qui part dans moins de 45 s quand l'index tombe juste devant elle.
///
/// Chaque recalage ne fait qu'avancer l'index : la ligne inseree passe apres ce qui part, jamais devant, et rien de ce qui etait la ne bouge. Le verdict n'est jamais
/// un refus ; [`PlaylistEditVerdict::moved`] dit le dernier recalage.
pub fn evaluate_insert<E: PlaylistRow>(list: &[E], to_index: i32, ctx: &PlaylistEditContext) -> PlaylistEditVerdict {
    let list = rows(list);
    let starts = estimated_starts(&list, ctx);
    let mut dest = clamp_index(to_index, first_pending(&list), list.len());
    let (mut moved, mut snapped) = (None, None);
    let mut again = true;
    while again {
        again = false;
        // Rien devant une ligne qui part : juste apres la derniere ligne protegee a l'index ou apres.
        for i in (dest..list.len()).rev() {
            if let Some(why) = protected(&list[i], &starts, ctx) {
                dest = i + 1;
                moved = Some(format!("placé après « {} », qui {why}", list[i].title));
                again = true;
                break;
            }
        }
        // Ecran : jamais au milieu, apres lui.
        if let Some(screen) = split_screen(&list, dest) {
            while dest < list.len() && list[dest].in_screen(screen) {
                dest += 1;
            }
            moved = Some(format!("placé après l'écran « {screen} » : un écran ne se coupe pas"));
            snapped = Some(screen.to_owned());
            again = true;
        }
        // Heure fixe imminente juste apres l'index (une commande ne compte pas) : apres elle.
        if let Some((i, x)) = following(&list, dest).filter(|(_, x)| x.is_imminent_hard(ctx)) {
            dest = i + 1;
            moved = Some(format!(
                "placé après l'heure fixe « {} », qui part dans moins de {} secondes",
                x.title,
                seconds(HARD_GUARD)
            ));
            again = true;
        }
    }
    PlaylistEditVerdict {
        refusal: None,
        index: index_i32(dest),
        snapped,
        moved,
    }
}

/// Premiere ligne en attente a partir de l'index, commandes exclues : celle devant laquelle on se glisserait.
fn following<R: std::borrow::Borrow<Row>>(list: &[R], dest: usize) -> Option<(usize, &Row)> {
    list.iter()
        .map(R::borrow)
        .enumerate()
        .skip(dest)
        .find(|(_, x)| x.is_pending && !x.is_command)
}

/// Voice track pose par un operateur entre deux lignes (complement ADR-0008 du 2026-11-16) : la voix est liee a sa voisine, elle ne se recale pas comme une
/// insertion, elle est refusee la ou une insertion serait recalee. Raison en francais, ou `None` si la voix peut etre posee a l'index `to_index` (compte dans la
/// liste entiere, comme [`Playlist::insert`]) :
///
/// - jamais avant la premiere ligne en attente (la voisine est deja passee) ;
/// - jamais devant une ligne engagee ou qui part dans moins de 20 s ;
/// - jamais au milieu d'un ecran ;
/// - jamais juste devant une heure fixe tiree qui part dans moins de 45 s.
pub fn bound_insert_refusal<E: PlaylistRow>(list: &[E], to_index: i32, ctx: &PlaylistEditContext) -> Option<String> {
    let list = rows(list);
    let to_index = usize::try_from(to_index).ok().filter(|i| *i >= first_pending(&list));
    let Some(to_index) = to_index else {
        return Some("La ligne voisine est déjà passée : le voice track ne peut plus être posé là.".to_owned());
    };
    let dest = to_index.min(list.len());
    let starts = estimated_starts(&list, ctx);
    for x in &list[dest..] {
        if let Some(why) = protected(x, &starts, ctx) {
            return Some(format!(
                "« {} » {why} : plus rien ne peut passer avant lui, le voice track n'est pas posé.",
                x.title
            ));
        }
    }
    if let Some(screen) = split_screen(&list, dest) {
        return Some(format!(
            "Le voice track tomberait au milieu de l'écran « {screen} » : un écran ne se coupe pas."
        ));
    }
    let (_, x) = following(&list, dest).filter(|(_, x)| x.is_imminent_hard(ctx))?;
    Some(too_close_to_hard(x))
}

fn too_close_to_hard(x: &Row) -> String {
    format!(
        "L'heure fixe « {} » part dans moins de {} secondes : plus rien ne peut se glisser juste avant elle.",
        x.title,
        seconds(HARD_GUARD)
    )
}

/// Juge un geste sur la ligne `entry_id`. `to_index` (deplacement seulement) : index voulu dans la liste sans la ligne deplacee, comme [`Playlist::move_to`]. Une
/// ligne inconnue ou deja terminee n'est pas jugee (verdict permis).
pub fn evaluate<E: PlaylistRow>(
    list: &[E],
    entry_id: i64,
    edit: PlaylistEdit,
    ctx: &PlaylistEditContext,
    to_index: i32,
) -> PlaylistEditVerdict {
    let list = rows(list);
    let Some(at) = list.iter().position(|e| e.id == entry_id).filter(|i| list[*i].is_pending) else {
        return PlaylistEditVerdict::at(to_index);
    };
    let entry = &list[at];
    let starts = estimated_starts(&list, ctx);
    let moves = matches!(edit, PlaylistEdit::Move | PlaylistEdit::MakeNext);

    // Liste sans la ligne deplacee : les index de Playlist::move_to y sont comptes.
    let rest: Vec<&Row> = list.iter().enumerate().filter(|(i, _)| *i != at).map(|(_, r)| r).collect();
    let first = first_pending(&rest);
    let mut dest = if edit == PlaylistEdit::MakeNext {
        first
    } else {
        clamp_index(to_index, first, rest.len())
    };
    if moves && dest == at {
        return PlaylistEditVerdict::at(index_i32(dest)); // deja a sa place : rien ne bouge, rien a refuser
    }

    if let Some(why) = protected(entry, &starts, ctx) {
        let verb = match edit {
            PlaylistEdit::Remove => "retiré",
            PlaylistEdit::Skip => "sauté",
            _ => "déplacé",
        };
        return PlaylistEditVerdict::refused(format!("« {} » {why} : il ne peut plus être {verb}.", entry.title));
    }
    if !moves {
        return PlaylistEditVerdict::at(-1);
    }

    // Heure fixe tiree par le moteur (sinon, en LIVE ou en ASSIST sans tir, « Jouer ensuite » un top puis PLAY NEXT reste le geste habituel) ; heure souple seulement
    // si le moteur enchaine tout seul.
    let set_by_time = match entry.timing {
        EntryTiming::Hard if ctx.hard_times_fire => Some("fixe"),
        EntryTiming::Soft if ctx.auto_chain => Some("souple"),
        _ => None,
    };
    if let Some(kind) = set_by_time.filter(|_| entry.fixed_time.is_some()) {
        return PlaylistEditVerdict::refused(format!(
            "« {} » est calé à heure {kind} : c'est son heure qui décide de sa place, il ne se déplace pas.",
            entry.title
        ));
    }

    // Ecran : jamais au milieu, ramene au bord (avant en remontant, apres en descendant ; apres si le debut de l'ecran est deja passe).
    let mut snapped = None;
    if let Some(screen) = split_screen(&rest, dest).filter(|s| !entry.in_screen(s)) {
        let (mut start, mut end) = (dest, dest);
        while start > 0 && rest[start - 1].in_screen(screen) {
            start -= 1;
        }
        while end < rest.len() && rest[end].in_screen(screen) {
            end += 1;
        }
        dest = if dest <= at && start >= first { start } else { end };
        snapped = Some(screen.to_owned());
    }

    // Rien ne passe devant une ligne engagee ou qui part dans moins de 20 s.
    for x in &rest[dest..] {
        if let Some(before) = protected(x, &starts, ctx) {
            return PlaylistEditVerdict::refused(format!("« {} » {before} : plus rien ne peut passer avant lui.", x.title));
        }
    }

    // Rien ne se glisse juste devant une heure fixe imminente (entre elle et la ligne qui la precede ; une commande ne compte pas).
    if let Some((_, x)) = following(&rest, dest).filter(|(_, x)| x.is_imminent_hard(ctx)) {
        return PlaylistEditVerdict::refused(too_close_to_hard(x));
    }

    PlaylistEditVerdict {
        snapped,
        ..PlaylistEditVerdict::at(index_i32(dest))
    }
}

/// Motif qui protege une ligne en attente (« est déjà en train de partir… », « part dans moins de 20 secondes »), sinon `None`.
fn protected(e: &Row, starts: &HashMap<i64, DateTime>, ctx: &PlaylistEditContext) -> Option<String> {
    if !e.is_pending {
        return None;
    }
    if ctx.is_committed.as_ref().is_some_and(|committed| committed(e.id)) {
        return Some("est déjà en train de partir à l'antenne".to_owned());
    }
    let guard = imminent_guard();
    starts
        .get(&e.id)
        .is_some_and(|start| start.since(ctx.now_utc) < guard)
        .then(|| format!("part dans moins de {} secondes", seconds(guard)))
}

/// Depart estime des lignes en attente : enchainement depuis la fin de la ligne a l'antenne en AUTO (temps d'antenne de chaque ligne), heure fixe a son heure quand
/// le moteur la tirera (sautee si elle est trop depassee, ligne ordinaire si les heures fixes ne sont pas tirees), heure souple au plus tot a son heure. Une commande
/// n'a pas de depart estime et ne decale pas la suite.
fn estimated_starts(list: &[Row], ctx: &PlaylistEditContext) -> HashMap<i64, DateTime> {
    let mut starts = HashMap::new();
    let mut t = ctx.on_air_remaining.filter(|_| ctx.auto_chain).map(|r| ctx.now_utc.plus(r));
    for e in list {
        // Une commande ne prend jamais l'antenne : aucun depart a proteger, la suite garde son heure (a heure fixe, elle est executee a son heure ou qu'elle soit dans
        // la liste).
        if !e.is_pending || e.is_command {
            continue;
        }
        let hard = e.hard_start.filter(|_| ctx.hard_times_fire);
        if hard.is_some_and(|hard| !e.fires(hard, ctx)) {
            continue; // trop en retard : le moteur la saute
        }
        let start = match (hard, e.timing, e.fixed_time) {
            (Some(hard), ..) => Some(hard),
            (None, EntryTiming::Soft, Some(soft)) => t.map(|t| t.max(soft)),
            _ => t,
        };
        if let Some(start) = start {
            starts.insert(e.id, start);
        }
        t = start.filter(|_| ctx.auto_chain).map(|start| start.plus(e.air));
    }
    starts
}
