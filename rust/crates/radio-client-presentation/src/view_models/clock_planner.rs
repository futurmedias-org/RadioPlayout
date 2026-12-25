//! Compteur de temps d'une horloge : chaque creneau recoit une duree planifiee (element fixe : sa duree ; tirage : moyenne de la categorie, sinon 3:30 ;
//! remplissage : jusqu'a sa borne ; spots : 30 s par spot ; ecran : sa duree cible, sinon 1:30 ; extraits : 8 s par titre), les reperes et les heures
//! fixes ou souples deplacent le curseur (trou ou debordement ecrit), et le total se compare a la cible. Calcul pur.
//!
//! Tous les temps passent par [`time_text`] : une position dans l'heure s'ecrit comme une duree depuis le top (« 0:00 », « 15:00 », « 1:00:00 »).

use std::sync::LazyLock;

use radio_contracts::{
    ClockDto, ClockSlotBranchDto, ClockSlotDto, ClockSlotKind, DateTime, LogListDto, PickSourceDto, clock_conditions, voice_slot_rules,
};
use radio_ui::{bindable, bindable_enum};

use crate::{numbers, services::wording, view_models::time_text};

pub const HOUR_MS: i32 = 3_600_000;
/// Tirage sans moyenne connue : 3:30.
pub const DEFAULT_PICK_MS: i32 = 210_000;
/// Element fixe dont la duree n'est pas connue du client (pas de mediatheque) : 30 s.
pub const DEFAULT_ITEM_MS: i32 = 30_000;
pub const SPOT_MS: i32 = 30_000;
pub const DEFAULT_SPOTS: i32 = 4;
/// 8 s par titre annonce, 3 titres par defaut.
pub const HOOK_MS: i32 = 8_000;
pub const DEFAULT_HOOKS: i32 = 3;
/// Bloc de sequence dont la sequence n'est pas connue (celle de la grille) : 3 titres.
pub const DEFAULT_TEMPLATE_ITEMS: i32 = 3;
/// Tolerance du generateur.
pub const TOLERANCE_MS: i32 = 30_000;
/// Ecran sans duree cible connue : 1:30.
pub const DEFAULT_SCREEN_MS: i32 = 90_000;
/// Texte d'un creneau d'une nature plus recente que ce poste.
pub const NEWER_KIND_HELP: &str = "Ce créneau vient d'une version plus récente du serveur : ce poste ne sait ni le lire ni l'enregistrer. Mettez ce poste à jour pour modifier cette horloge.";

/// Nature d'un creneau : libelle, abrege, cle de pinceau et explication (menu d'ajout, pastilles, infobulles).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockKindInfo {
    pub kind: ClockSlotKind,
    pub label: &'static str,
    pub short: &'static str,
    pub brush_key: &'static str,
    pub help: &'static str,
    /// Pourquoi la nature ne peut pas etre choisie avec ce serveur : entree grisee, cette phrase en infobulle.
    pub unavailable: Option<&'static str>,
}

bindable!(record ClockKindInfo { label, short, brush_key, help, unavailable, fn is_available, fn tip });

impl ClockKindInfo {
    pub fn is_available(&self) -> bool {
        self.unavailable.is_none()
    }

    /// Infobulle de l'entree : la raison quand elle est grisee, sinon l'explication.
    pub fn tip(&self) -> &'static str {
        self.unavailable.unwrap_or(self.help)
    }
}

fn kind(kind: ClockSlotKind, brush_key: &'static str, help: &'static str) -> ClockKindInfo {
    ClockKindInfo {
        kind,
        label: wording::slot_kind_name(kind),
        short: wording::slot_kind_short(kind),
        brush_key,
        help,
        unavailable: None,
    }
}

static KINDS: LazyLock<[ClockKindInfo; 9]> = LazyLock::new(|| {
    [
        kind(
            ClockSlotKind::Pick,
            "Brush.Type.Music",
            "Un titre choisi dans une catégorie selon les règles de rotation. Durée estimée : moyenne de la catégorie, sinon 3:30.",
        ),
        kind(
            ClockSlotKind::Item,
            "Brush.Type.Jingle",
            "Un élément précis de la médiathèque (jingle, indicatif, habillage, flash). Sa durée réelle compte dans l'heure.",
        ),
        kind(
            ClockSlotKind::Template,
            "Brush.Mode.Assist",
            "Les catégories du bloc n de la séquence musicale de l'heure (celle de la grille, ou une séquence imposée ici), dans l'ordre, une fois.",
        ),
        kind(
            ClockSlotKind::Marker,
            "Brush.Alert",
            "Donne une heure à l'élément suivant : fixe (coupe ce qui précède) ou souple (attend la fin du titre en cours), à l'heure indiquée depuis le top.",
        ),
        kind(
            ClockSlotKind::Fill,
            "Brush.Mode.Live",
            "Titres tirés en boucle (catégorie, ou bloc de séquence) jusqu'à la borne « jusqu'à », sinon jusqu'au prochain repère, sinon la fin de l'heure. « Au plus » plafonne le nombre de titres.",
        ),
        kind(
            ClockSlotKind::AdBreak,
            "Brush.Info",
            "Les spots réservés par les campagnes pour cette liste, ce jour et cette heure, par priorité décroissante. « Au plus » plafonne le nombre de spots ; estimation 30 s par spot.",
        ),
        kind(
            ClockSlotKind::AutoHook,
            "Brush.Type.Bed",
            "Montage des extraits des n prochains titres (3 par défaut, 8 s chacun), rendu par l'automation au préchargement. Le libellé est le titre affiché à l'antenne.",
        ),
        kind(
            ClockSlotKind::ListInsert,
            "Brush.Type.Ad",
            "Les lignes de l'écran choisi (Écran pub H15, H45…), généré avec la journée, recopiées ici dans l'heure et groupées sous son nom. Enchaîné : il suit le bloc précédent ; à heure fixe : il part à l'heure dite. Son événement ne l'insère plus une seconde fois. Estimation : durée cible de l'écran.",
        ),
        kind(
            ClockSlotKind::VoiceTrack,
            "Brush.Type.News",
            "La place d'une voix enregistrée à l'avance (Programmation › VOICE TRACK), avec sa durée prévue, réservée dans l'heure (20 s par défaut, de 1 s à 10 min). Encore vide quand l'heure est chargée à l'antenne, elle est retirée : une voix manquante ne passe jamais. Liste principale seulement.",
        ),
    ]
});

static CONDITION: LazyLock<ClockKindInfo> = LazyLock::new(|| {
    kind(
        ClockSlotKind::Condition,
        "Brush.Mode.Auto",
        "Selon le jour et l'heure, à la minute : le premier cas qui correspond gagne, sinon « Sinon ». Un cas donne un élément fixe, un titre tiré ou rien. \
         Jugé à sa position prévue dans l'horloge : une heure souple le juge à sa propre minute.",
    )
});

/// Les neuf natures de creneau, une couleur chacune, sans doublon.
pub fn kinds() -> &'static [ClockKindInfo] {
    &*KINDS
}

/// Creneau « Condition » (contrat 1.30) : propose par [`kinds_for`] seulement, grise face a un serveur plus ancien.
pub fn condition() -> &'static ClockKindInfo {
    &CONDITION
}

/// Les natures proposees par l'editeur : les neuf, puis « Condition », grisee avec sa raison si le serveur ne la connait pas ou si l'horloge est
/// celle d'un ecran.
pub fn kinds_for(supports_conditions: bool, main_list: bool) -> Vec<ClockKindInfo> {
    let unavailable = match (supports_conditions, main_list) {
        (false, _) => Some(clock_conditions::TOO_OLD_SERVER),
        (true, false) => Some(clock_conditions::MAIN_LIST_ONLY),
        (true, true) => None,
    };
    let condition = ClockKindInfo {
        unavailable,
        ..condition().clone()
    };
    kinds().iter().cloned().chain([condition]).collect()
}

/// Nature que ce poste ne connait pas (venue d'un serveur plus recent) : lue telle quelle, jamais modifiee ni enregistree.
pub fn is_newer(kind: ClockSlotKind) -> bool {
    matches!(kind, ClockSlotKind::Unknown(_))
}

pub fn info(kind: ClockSlotKind) -> ClockKindInfo {
    if kind == ClockSlotKind::Condition {
        return condition().clone();
    }
    kinds().iter().find(|k| k.kind == kind).cloned().unwrap_or(ClockKindInfo {
        kind,
        label: "Créneau d'un type plus récent",
        short: "Récent",
        brush_key: "Brush.Text.Secondary",
        help: NEWER_KIND_HELP,
        unavailable: None,
    })
}

/// Choix de timing d'un creneau : 0 enchaine, 1 heure fixe, 2 heure souple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimingChoice {
    pub value: i32,
    pub label: &'static str,
    pub help: &'static str,
}

pub const TIMINGS: [TimingChoice; 3] = [
    TimingChoice {
        value: 0,
        label: "Enchaîné",
        help: "Part à la fin de l'élément précédent.",
    },
    TimingChoice {
        value: 1,
        label: "Heure fixe",
        help: "Part exactement à l'heure dite : ce qui précède est coupé (fondu).",
    },
    TimingChoice {
        value: 2,
        label: "Heure souple",
        help: "Part au plus tôt à l'heure dite : attend la fin du titre en cours.",
    },
];

/// Lettre du timing sur la vue de l'heure (H fixe, S souple).
pub fn timing_letter(timing: i32) -> &'static str {
    match timing {
        1 => "H",
        2 => "S",
        _ => "",
    }
}

/// Mot du timing : « fixe », « souple », rien pour un creneau enchaine.
pub fn timing_word(timing: i32) -> &'static str {
    match timing {
        1 => "fixe",
        2 => "souple",
        _ => "",
    }
}

/// Couleurs d'horloge proposees en un clic ; le champ reste libre.
pub const PALETTE: [&str; 12] = [
    "#4A90E2", "#E8A33D", "#6C5CE7", "#2ECC71", "#E74C3C", "#12A5A0", "#D95F8B", "#C9A227", "#7A8A99", "#8E5BD9", "#00A3E0", "#38B2AC",
];

bindable_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SegmentType { Slot, Marker, Gap, Overrun }
}

/// Un segment de la vue de l'heure : un creneau, un repere (hauteur nulle), un trou ou un debordement avant une heure fixe.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub type_: SegmentType,
    pub slot_index: i32,
    pub kind: ClockSlotKind,
    pub start_ms: i32,
    pub end_ms: i32,
    pub label: String,
    pub color_hex: Option<String>,
    pub brush_key: &'static str,
    pub is_estimated: bool,
    pub timing: i32,
}

bindable!(record Segment {
    type_, slot_index, start_ms, end_ms, label, color_hex, brush_key, is_estimated, timing, fn length_ms, fn tooltip
});

impl Segment {
    pub fn length_ms(&self) -> i32 {
        self.end_ms.saturating_sub(self.start_ms).max(0)
    }

    pub fn tooltip(&self) -> String {
        let (start, end, length) = (time(self.start_ms), time(self.end_ms), time(self.length_ms()));
        match self.type_ {
            SegmentType::Gap => format!(
                "Trou de {length} avant {end} : rien n'est planifié, l'antenne attendrait en silence (ou le générateur signale un trou)."
            ),
            SegmentType::Overrun => format!("Débordement de {length} : ce qui précède dépasse l'heure fixe {start} et sera coupé."),
            SegmentType::Marker => format!("Repère {} à {start}", if self.timing == 2 { "souple" } else { "fixe" }),
            SegmentType::Slot => {
                let about = if self.is_estimated { "≈ " } else { "" };
                format!("{} · {} · {start} → {end} ({about}{length})", self.slot_index + 1, self.label)
            }
        }
    }
}

/// Resultat par creneau : debut, fin, duree estimee ou reelle, ecart au repere (trou > 0, debordement < 0).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SlotPlan {
    pub start_ms: i32,
    pub end_ms: i32,
    pub is_estimated: bool,
    pub gap_ms: i32,
}

impl SlotPlan {
    pub fn length_ms(&self) -> i32 {
        self.end_ms.saturating_sub(self.start_ms).max(0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub segments: Vec<Segment>,
    pub slots: Vec<SlotPlan>,
    pub planned_ms: i32,
    pub target_ms: i32,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            segments: Vec::new(),
            slots: Vec::new(),
            planned_ms: 0,
            target_ms: HOUR_MS,
        }
    }
}

impl Plan {
    pub fn has_target(&self) -> bool {
        self.target_ms > 0
    }

    pub fn delta_ms(&self) -> i32 {
        self.planned_ms.saturating_sub(self.target_ms)
    }

    pub fn is_over(&self) -> bool {
        self.has_target() && self.delta_ms() > TOLERANCE_MS
    }

    pub fn is_under(&self) -> bool {
        self.has_target() && self.delta_ms() < -TOLERANCE_MS
    }

    pub fn is_on_time(&self) -> bool {
        self.has_target() && !self.is_over() && !self.is_under()
    }

    pub fn has_estimates(&self) -> bool {
        self.segments.iter().any(|s| s.is_estimated)
    }

    /// « 1:00:00 · écart +0:00 », « 20:00 · écart −40:00 » ; sans cible « 2:30 planifié (écran sans durée cible) ».
    pub fn balance_text(&self) -> String {
        let planned = time(self.planned_ms);
        if self.has_target() {
            format!("{planned} · écart {}", time_text::signed_ms(self.delta_ms().into()))
        } else {
            format!("{planned} planifié (écran sans durée cible)")
        }
    }

    /// Etat (badge, toujours ecrit) : À L'HEURE, MANQUE, DÉBORDE, SANS CIBLE.
    pub fn state_label(&self) -> &'static str {
        if !self.has_target() {
            "SANS CIBLE"
        } else if self.is_over() {
            "DÉBORDE"
        } else if self.is_under() {
            "MANQUE"
        } else {
            "À L'HEURE"
        }
    }

    /// Etat avec la valeur qui pose probleme : « MANQUE 1:30 », « DÉBORDE 1:40 ».
    pub fn state_text(&self) -> String {
        if self.is_over() || self.is_under() {
            format!("{} {}", self.state_label(), time(self.delta_ms()))
        } else {
            self.state_label().to_owned()
        }
    }
}

/// Ce que le client sait en plus des creneaux : durees d'elements fixes, moyennes de categories, couleurs, taille des blocs de sequence. `None` : inconnu.
pub trait ClockFacts {
    fn item_duration(&self, _media_item_id: i64) -> Option<i32> {
        None
    }

    fn item_title(&self, _media_item_id: i64) -> Option<String> {
        None
    }

    fn category_average(&self, _category_id: i32) -> Option<i32> {
        None
    }

    fn category_code(&self, _category_id: i32) -> Option<String> {
        None
    }

    fn category_color(&self, _category_id: i32) -> Option<String> {
        None
    }

    fn template_code(&self, _template_id: i32) -> Option<String> {
        None
    }

    /// Nombre de categories du bloc de la sequence.
    fn template_block_count(&self, _template_id: i32, _block: i32) -> Option<i32> {
        None
    }

    /// Nom et duree cible de la liste d'un ecran.
    fn screen_list(&self, _list_id: i32) -> Option<(String, Option<i32>)> {
        None
    }

    /// Creneaux Condition : debut, en heure locale de la station, de l'heure pour laquelle le compteur les juge ; `None` : cas « Sinon ».
    fn condition_hour(&self) -> Option<DateTime> {
        None
    }
}

/// Rien de plus que les creneaux.
pub struct NoFacts;

impl ClockFacts for NoFacts {}

/// Jugement d'un creneau Condition : position jugee (ms depuis le top) et cas retenu (-1 : aucun).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConditionVerdict {
    pub offset_ms: i32,
    pub branch: i32,
}

/// Juge les creneaux Condition de l'horloge (`ordered`, dans l'ordre) comme le serveur. Sans heure : le dernier cas (« Sinon »). `None` pour les
/// autres natures.
pub fn judge(ordered: &[ClockSlotDto], target_ms: i32, hour: Option<DateTime>) -> Vec<Option<ConditionVerdict>> {
    if !clock_conditions::has_condition(ordered) {
        return vec![None; ordered.len()];
    }
    let judged = clock_conditions::judged_offsets_ms(ordered, judging_target(target_ms));
    let verdict = |(slot, offset_ms): (&ClockSlotDto, i32)| {
        let branches = slot.branches.as_deref();
        (slot.kind == ClockSlotKind::Condition).then(|| ConditionVerdict {
            offset_ms,
            branch: match hour {
                Some(hour) => clock_conditions::match_branch(branches, hour.add_ms(offset_ms.into())),
                None => branches.map_or(0, <[_]>::len) as i32 - 1,
            },
        })
    };
    ordered.iter().zip(judged).map(verdict).collect()
}

/// Cible du jugement : celle de la liste, a defaut l'heure.
pub fn judging_target(target_ms: i32) -> i32 {
    if target_ms > 0 { target_ms } else { HOUR_MS }
}

/// Parti a `start_ms` au lieu de `judged_ms`, le creneau changerait-il de cas pour au moins une des 168 heures de la semaine ?
pub fn case_shifts(branches: Option<&[ClockSlotBranchDto]>, judged_ms: i32, start_ms: i32) -> bool {
    if branches.is_none_or(<[_]>::is_empty) || judged_ms == start_ms {
        return false;
    }
    let sunday = DateTime::local(2024, 1, 7, 0, 0, 0); // un dimanche, comme clock_conditions::hits
    (0..7 * 24).any(|hour| {
        let at = |offset: i32| clock_conditions::match_branch(branches, sunday.add_ms(hour * i64::from(HOUR_MS) + i64::from(offset)));
        at(judged_ms) != at(start_ms)
    })
}

/// Cible d'une horloge selon sa liste : 60 min pour la principale, la duree cible de l'ecran sinon (0 = pas de cible).
pub fn target_for(list: Option<&LogListDto>) -> i32 {
    match list {
        Some(list) if !list.is_main() => list.target_ms.unwrap_or(0).max(0),
        _ => HOUR_MS,
    }
}

pub fn compute(slots: &[ClockSlotDto], target_ms: i32, facts: &dyn ClockFacts) -> Plan {
    let mut ordered = slots.to_vec();
    ordered.sort_by_key(|s| s.position);
    // Les conditions sont remplacees par ce que l'heure d'apercu deroulerait, comme le generateur avant de derouler l'heure.
    let verdicts = judge(&ordered, target_ms, facts.condition_hour());
    for (slot, verdict) in ordered.iter_mut().zip(verdicts) {
        if let Some(verdict) = verdict {
            *slot = clock_conditions::effective(slot, verdict.branch);
        }
    }
    let mut segments = Vec::new();
    let mut plans = Vec::with_capacity(ordered.len());
    let mut cursor = 0;
    for (index, slot) in ordered.iter().enumerate() {
        let slot_index = index as i32;
        let is_marker = slot.kind == ClockSlotKind::Marker;
        let mut gap = 0;
        if is_marker || slot.timing != 0 {
            let timing = if is_marker && slot.timing == 0 { 1 } else { slot.timing };
            let at = slot.offset_ms.max(0);
            gap = at.saturating_sub(cursor);
            let mark = |type_, start_ms, end_ms, label, brush_key| Segment {
                type_,
                slot_index,
                kind: slot.kind,
                start_ms,
                end_ms,
                label,
                color_hex: None,
                brush_key,
                is_estimated: false,
                timing,
            };
            if gap > 0 {
                segments.push(mark(SegmentType::Gap, cursor, at, format!("TROU {}", time(gap)), "Brush.Alert"));
                cursor = at;
            } else if gap < 0 && timing == 1 {
                segments.push(mark(
                    SegmentType::Overrun,
                    at,
                    cursor,
                    format!("DÉBORDE {}", time(gap)),
                    "Brush.OnAir",
                ));
                cursor = at;
            }
            // Heure souple en retard : l'element attend la fin du precedent, le curseur ne bouge pas.
            if is_marker {
                let label = format!("{} {}", timing_letter(timing), time(at));
                segments.push(mark(SegmentType::Marker, at, at, label, info(ClockSlotKind::Marker).brush_key));
                plans.push(SlotPlan {
                    start_ms: at,
                    end_ms: at,
                    is_estimated: false,
                    gap_ms: gap,
                });
                continue;
            }
        }

        let (length, is_estimated, label) = length(&ordered, index, cursor, target_ms, facts);
        let end_ms = cursor.saturating_add(length);
        let color_hex = match slot.kind {
            ClockSlotKind::Pick | ClockSlotKind::Fill => slot.source.category_id.and_then(|id| facts.category_color(id)),
            _ => None,
        };
        segments.push(Segment {
            type_: SegmentType::Slot,
            slot_index,
            kind: slot.kind,
            start_ms: cursor,
            end_ms,
            label,
            color_hex,
            brush_key: info(slot.kind).brush_key,
            is_estimated,
            timing: slot.timing,
        });
        plans.push(SlotPlan {
            start_ms: cursor,
            end_ms,
            is_estimated,
            gap_ms: gap,
        });
        cursor = end_ms;
    }
    Plan {
        segments,
        slots: plans,
        planned_ms: cursor,
        target_ms,
    }
}

/// Duree planifiee du creneau, estimee ou non, et son libelle.
fn length(ordered: &[ClockSlotDto], index: usize, cursor: i32, target_ms: i32, facts: &dyn ClockFacts) -> (i32, bool, String) {
    let slot = &ordered[index];
    let own_label = slot.label.clone().filter(|label| !label.is_empty());
    let block = slot.block.max(1);
    let template_code = || match slot.music_template_id {
        Some(id) => facts.template_code(id).unwrap_or_else(|| format!("séquence #{id}")),
        None => "séquence de l'heure".to_owned(),
    };
    match slot.kind {
        ClockSlotKind::Item => {
            let known = slot.media_item_id.and_then(|id| facts.item_duration(id));
            let title = own_label.unwrap_or_else(|| match slot.media_item_id {
                Some(id) => facts.item_title(id).unwrap_or_else(|| format!("élément #{id}")),
                None => "élément à choisir".to_owned(),
            });
            (known.unwrap_or(DEFAULT_ITEM_MS), known.is_none(), title)
        }
        ClockSlotKind::Pick => {
            let (ms, code) = pick_ms(&slot.source, facts);
            let label = own_label.or(code).unwrap_or_else(|| "catégorie à choisir".to_owned());
            (ms, true, label)
        }
        ClockSlotKind::Template => {
            let count = slot.music_template_id.and_then(|id| facts.template_block_count(id, block));
            let count = count.unwrap_or(DEFAULT_TEMPLATE_ITEMS).max(1);
            let label = own_label.unwrap_or_else(|| format!("{} · bloc {block} ({count} titres)", template_code()));
            (count.saturating_mul(DEFAULT_PICK_MS), true, label)
        }
        ClockSlotKind::Fill => {
            let next = || next_timed_offset(ordered, index);
            let end = if target_ms > 0 { target_ms } else { cursor };
            let mut until = slot.fill_until_ms.or_else(next).unwrap_or(end);
            if slot.fill_until_ms.is_some() {
                // Un ecran a heure dite juste apres le bloc, plus tard que sa borne, est vise par le bloc.
                if let Some(screen) = ordered.get(index + 1)
                    && screen.kind == ClockSlotKind::ListInsert
                    && screen.timing != 0
                {
                    until = until.max(screen.offset_ms);
                }
            } else {
                // Sans borne, le remplissage reserve la duree prevue des voix qui le suivent avant le prochain repere.
                until = until.saturating_sub(voice_slots_after(ordered, index));
            }
            let mut length = until.saturating_sub(cursor).max(0);
            let (pick, code) = pick_ms(&slot.source, facts);
            if let Some(max) = slot.max_items.filter(|max| *max > 0) {
                length = length.min(max.saturating_mul(pick));
            }
            let label = own_label.unwrap_or_else(|| {
                let source = code.unwrap_or_else(|| format!("{} · bloc {block}", template_code()));
                format!("{source} → {}", time(until))
            });
            (length, true, label)
        }
        ClockSlotKind::AdBreak => {
            let spots = slot.max_items.filter(|max| *max > 0).unwrap_or(DEFAULT_SPOTS);
            let label = format!("{} (≤ {spots} spots)", slot.label.as_deref().unwrap_or("Spots"));
            (spots.saturating_mul(SPOT_MS), true, label)
        }
        ClockSlotKind::AutoHook => {
            let count = slot.max_items.unwrap_or(DEFAULT_HOOKS).clamp(1, 10);
            let label = format!("{} ({count} titres)", slot.label.as_deref().unwrap_or("Extraits à venir"));
            (count * HOOK_MS, false, label)
        }
        ClockSlotKind::ListInsert => {
            let (name, target) = slot.log_list_id.and_then(|id| facts.screen_list(id)).unzip();
            let label = name.or_else(|| slot.label.clone()).unwrap_or_else(|| "écran à choisir".to_owned());
            (target.flatten().filter(|ms| *ms > 0).unwrap_or(DEFAULT_SCREEN_MS), true, label)
        }
        ClockSlotKind::VoiceTrack => {
            let label = own_label.unwrap_or_else(|| voice_slot_rules::PENDING_TITLE.to_owned());
            (voice_slot_rules::nominal(slot.duration_ms), false, label)
        }
        // Reste une condition apres le jugement : cas « rien », ou aucun cas.
        ClockSlotKind::Condition => (0, false, format!("{} : rien", own_label.as_deref().unwrap_or("condition"))),
        ClockSlotKind::Marker | ClockSlotKind::Unknown(_) => (0, false, slot.label.clone().unwrap_or_default()),
    }
}

/// Duree et code d'un tirage.
fn pick_ms(source: &PickSourceDto, facts: &dyn ClockFacts) -> (i32, Option<String>) {
    let Some(id) = source.category_id else {
        return (DEFAULT_PICK_MS, None);
    };
    let average = facts.category_average(id).filter(|ms| *ms > 0).unwrap_or(DEFAULT_PICK_MS);
    (average, Some(facts.category_code(id).unwrap_or_else(|| format!("catégorie #{id}"))))
}

/// Duree prevue des emplacements voice track qui suivent un remplissage, jusqu'au prochain repere, remplissage ou creneau a heure dite.
pub fn voice_slots_after(ordered: &[ClockSlotDto], index: usize) -> i32 {
    let after = ordered.iter().skip(index + 1);
    after
        .take_while(|s| !matches!(s.kind, ClockSlotKind::Marker | ClockSlotKind::Fill) && s.timing == 0)
        .filter(|s| s.kind == ClockSlotKind::VoiceTrack)
        .fold(0, |sum: i32, s| sum.saturating_add(voice_slot_rules::nominal(s.duration_ms)))
}

/// Borne d'un remplissage sans « jusqu'à » : le prochain repere ou creneau a heure fixe ou souple.
pub fn next_timed_offset(ordered: &[ClockSlotDto], index: usize) -> Option<i32> {
    let mut after = ordered.iter().skip(index + 1);
    after
        .find(|s| s.kind == ClockSlotKind::Marker || s.timing != 0)
        .map(|s| s.offset_ms)
}

/// Resume court : « 12 créneaux · à l'heure », « 3 créneaux · déborde de 1:32 », « 2 créneaux · ≈ 3:00 » (ecran sans cible).
pub fn summary(clock: &ClockDto, list: Option<&LogListDto>, facts: &dyn ClockFacts) -> String {
    let count = clock.slots.len();
    if count == 0 {
        return "horloge vide : aucun créneau".to_owned();
    }
    let plan = compute(&clock.slots, clock_target(clock, list), facts);
    let state = if !plan.has_target() {
        format!("{}{}", about(&plan), time(plan.planned_ms))
    } else if plan.is_over() {
        format!("déborde de {}", time(plan.delta_ms()))
    } else if plan.is_under() {
        format!("manque {}", time(plan.delta_ms()))
    } else {
        "à l'heure".to_owned()
    };
    format!("{count} créneau{} · {state}", if count > 1 { "x" } else { "" })
}

/// Total planifie, pour une infobulle : « ≈ 1:00:00 planifié pour 1:00:00 (écart +0:00) ».
pub fn detail(clock: &ClockDto, list: Option<&LogListDto>, facts: &dyn ClockFacts) -> String {
    if clock.slots.is_empty() {
        return "aucun créneau : les heures générées avec elle seraient vides".to_owned();
    }
    let plan = compute(&clock.slots, clock_target(clock, list), facts);
    let target = if plan.has_target() {
        format!(
            " pour {} (écart {})",
            time(plan.target_ms),
            time_text::signed_ms(plan.delta_ms().into())
        )
    } else {
        " (écran sans durée cible)".to_owned()
    };
    format!("{}{} planifié{target}", about(&plan), time(plan.planned_ms))
}

fn about(plan: &Plan) -> &'static str {
    if plan.has_estimates() { "≈ " } else { "" }
}

/// Sans liste connue, celle de l'horloge n'a pas de duree cible.
fn clock_target(clock: &ClockDto, list: Option<&LogListDto>) -> i32 {
    match list {
        Some(_) => target_for(list),
        None if clock.log_list_id == LogListDto::MAIN_ID => HOUR_MS,
        None => 0,
    }
}

/// Position dans l'heure ou duree : « 0:00 », « 15:00 », « 1:00:00 ».
pub fn time(ms: i32) -> String {
    time_text::duration_ms(i64::from(ms).abs())
}

/// Ancien format « mm:ss », sans passage a l'heure.
pub fn clock(ms: i32) -> String {
    let total = (u64::from(ms.unsigned_abs()) + 500) / 1000;
    format!("{:02}:{:02}", total / 60, total % 60)
}

/// Ancien ecart signe : « −01:30 ».
pub fn signed(ms: i32) -> String {
    format!("{}{}", if ms < 0 { "−" } else { "+" }, clock(ms))
}

/// « 12:30 » → 750 000 ms ; « 12 » → 12 minutes ; « 1:02:30 » accepte ; « 45s » → 45 s.
pub fn parse_clock(text: &str) -> Option<i32> {
    let text = text.trim().replace(',', ".").replace('\'', ":").replace('"', " ");
    let text = text.trim();
    let to_ms = |seconds: f64| (seconds * 1000.0).round_ties_even() as i32;
    let value = |part: &str| numbers::parse_float(part).filter(|v| *v >= 0.0);
    if let Some(seconds) = text.strip_suffix(['s', 'S']) {
        return value(seconds).map(to_ms);
    }
    let parts = text.split(':').map(value).collect::<Option<Vec<_>>>()?;
    match parts[..] {
        [minutes] => Some(to_ms(minutes * 60.0)),
        [minutes, seconds] => Some(to_ms(minutes * 60.0 + seconds)),
        [hours, minutes, seconds] => Some(to_ms(hours * 3600.0 + minutes * 60.0 + seconds)),
        _ => None,
    }
}
