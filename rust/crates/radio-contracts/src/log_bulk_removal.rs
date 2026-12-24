//! Porté de `LogBulkRemoval.cs`.
//!
//! Regles et phrases du retrait groupe de lignes du log (complement ADR-0011 du 2026-11-17), communes au serveur, au poste et a sa
//! demonstration. Chaque ligne est jugee seule : une ligne protegee reste, les autres partent. Les memes regles servent a la confirmation du poste
//! (ce qu'il sait) et au serveur (qui tranche, avec son heure).

use indexmap::IndexMap;

use crate::media::ItemKind;
use crate::scheduling::{LogEntryDto, LogHourDto};
use crate::time::DateTime;
use crate::{record, text};

record! {
    /// Retrait groupe de lignes du log (POST S/log/entries/remove) : les lignes choisies, de une ou plusieurs heures.
    pub struct LogEntriesRemovalRequest {
        pub entry_ids: Vec<i64>,
    }
}

record! {
    /// Une ligne demandee : retiree, ou gardee avec sa raison (`reason`, phrase de `log_bulk_removal` ou refus du serveur pour
    /// son heure). `hour_start_utc` : heure de la ligne (null pour une ligne inconnue du serveur : deja retiree, heure regeneree).
    pub struct LogEntryRemovalLineDto {
        pub entry_id: i64,
        pub hour_start_utc: Option<DateTime>,
        pub artist: String,
        pub title: String,
        pub reason: Option<String>,
    }
}

record! {
    /// Resultat du retrait groupe : les heures modifiees, a jour (une seule ecriture par heure touchee), les lignes retirees et les lignes gardees avec
    /// leur raison. Rien d'autre n'a change : une heure dont aucune ligne ne pouvait partir n'est pas ecrite (ni version, ni audit d'heure).
    pub struct LogEntriesRemovalDto {
        pub hours: Vec<LogHourDto>,
        pub removed: Vec<LogEntryRemovalLineDto>,
        pub kept: Vec<LogEntryRemovalLineDto>,
    }
}

/// Premier contrat mineur qui connait POST S/log/entries/remove : en dessous, le poste grise le retrait de plusieurs lignes.
pub const FIRST_CONTRACT_MINOR: i32 = 32;
/// Taille maximale d'une demande (une journee entiere de lignes tient largement).
pub const MAX_LINES: i32 = 2000;
pub const TOO_OLD: &str = "ce serveur est trop ancien pour retirer plusieurs lignes d'un coup (contrat 1.32 requis) : retirez-les une à une, ou mettez-le à jour.";
// Raisons d'une ligne gardee.
pub const KEPT_LOADED: &str = "heure déjà chargée dans la playlist d'antenne";
pub const KEPT_SCREEN: &str = "ligne d'un écran pub (elle se retire avec l'écran ou dans sa liste)";
pub const KEPT_VOICE: &str = "voix enregistrée (elle se retire seule)";
pub const KEPT_PAST: &str = "déjà passée";
pub const KEPT_UNKNOWN: &str = "introuvable (déjà retirée, ou heure régénérée)";
pub const KEPT_SERVER_ERROR: &str = "erreur du serveur pendant l'écriture (réessayez)";
pub const KEPT_UNCERTAIN: &str = "erreur du serveur, état incertain (relisez l'heure avant de réessayer)";
/// Lignes nommees dans une confirmation, au plus, par heure et pour les lignes gardees.
pub const SHOWN: i32 = 4;

/// La ligne porte une voix enregistree : voice track (emplacement rempli compris) ou voix posee pendant la ligne. Un emplacement encore vide
/// (« à enregistrer ») n'en porte pas : il part avec les autres.
pub fn has_recorded_voice(kind: ItemKind, is_empty_voice_slot: bool, has_overlay: bool) -> bool {
    has_overlay || (kind == ItemKind::Voicetrack && !is_empty_voice_slot)
}

/// Pourquoi la ligne ne part pas, null si elle peut partir. Dans l'ordre : heure chargee, ligne d'un ecran pub integre, ligne deja passee ou
/// commencee (depart prevu a `scheduled_at_utc` au plus tard a `now_utc`), voix enregistree.
pub fn refusal(
    hour_loaded: bool,
    in_screen: bool,
    recorded_voice: bool,
    scheduled_at_utc: DateTime,
    now_utc: DateTime,
) -> Option<&'static str> {
    if hour_loaded {
        Some(KEPT_LOADED)
    } else if in_screen {
        Some(KEPT_SCREEN)
    } else if scheduled_at_utc <= now_utc {
        Some(KEPT_PAST)
    } else if recorded_voice {
        Some(KEPT_VOICE)
    } else {
        None
    }
}

/// [`refusal`] d'une ligne lue par le poste (`hour_state` 1 = chargée).
pub fn line_refusal(line: &LogEntryDto, hour_state: i32, now_utc: DateTime) -> Option<&'static str> {
    let voice = has_recorded_voice(line.kind, line.is_empty_voice_slot(), line.overlay.is_some());
    refusal(
        hour_state == 1,
        line.screen_list_id.is_some(),
        voice,
        line.scheduled_at_utc,
        now_utc,
    )
}

/// « 14:00 », « 14:00 et 15:00 », « 14:00, 15:00 et 16:00 ».
pub fn hours(hour_labels: &[impl AsRef<str>]) -> String {
    let labels: Vec<&str> = hour_labels.iter().map(AsRef::as_ref).collect();
    match labels.as_slice() {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [first @ .., last] => format!("{} et {last}", first.join(", ")),
    }
}

/// « Retirer 5 lignes de l'heure 14:00 ? », « Retirer 7 lignes des heures 14:00 et 15:00 ? ».
pub fn question(count: i32, hour_labels: &[impl AsRef<str>]) -> String {
    let lines = if count == 1 {
        "1 ligne".to_owned()
    } else {
        format!("{count} lignes")
    };
    let which = if hour_labels.len() <= 1 { "de l'heure" } else { "des heures" };
    format!("Retirer {lines} {which} {} ?", hours(hour_labels))
}

fn others(more: usize) -> String {
    match more {
        0 => String::new(),
        1 => " et 1 autre".to_owned(),
        n => format!(" et {n} autres"),
    }
}

/// « « A », « B », « C », « D » et 2 autres ».
pub fn names(labels: &[impl AsRef<str>]) -> String {
    let shown: Vec<String> = labels.iter().take(SHOWN as usize).map(|l| format!("« {} »", l.as_ref())).collect();
    shown.join(", ") + &others(labels.len() - shown.len())
}

/// Lignes d'une heure qui partent : libellé de l'heure, libellés des lignes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedHour {
    pub hour: String,
    pub lines: Vec<String>,
}

/// Une ligne qui reste : libellé de l'heure (vide si inconnue), libellé de la ligne, raison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptLine {
    pub hour: String,
    pub line: String,
    pub reason: String,
}

/// Le detail de la confirmation : ce qui part, heure par heure (`removed` : libelle de l'heure, libelles des lignes), ce qui
/// reste et pourquoi (`kept` : libelle de l'heure, libelle de la ligne, raison).
pub fn detail(removed: &[RemovedHour], kept: &[KeptLine]) -> String {
    let count: usize = removed.iter().map(|r| r.lines.len()).sum();
    let hours = if removed.iter().filter(|r| !r.lines.is_empty()).count() > 1 {
        ", une écriture par heure"
    } else {
        ""
    };
    let head = if count == 1 {
        "La ligne quitte le log.".to_owned()
    } else {
        format!("Elles quittent le log{hours}.")
    };
    let named: Vec<String> = removed.iter().map(|r| format!("{} : {}", r.hour, names(&r.lines))).collect();
    let mut parts = vec![
        format!(
            "{head} Dans l'heure, les lignes qui suivent partent plus tôt, jusqu'à la prochaine heure fixe ; une heure fixe portée par une ligne retirée passe à la ligne suivante."
        ),
        named.join(" ; ") + ".",
    ];
    if !kept.is_empty() {
        parts.push(kept_sentence(kept, false));
    }
    parts.join(" ")
}

/// « 3 lignes ne seront pas retirées. Ligne d'un écran pub (elle se retire avec l'écran ou dans sa liste) : « E » (14:00), « F » (14:00). Déjà
/// passée : « G » (13:00). » : regroupees par raison, dans l'ordre de leur premiere ligne, chaque ligne avec son heure.
pub fn kept_sentence(kept: &[KeptLine], done: bool) -> String {
    let verb = match (done, kept.len() == 1) {
        (true, true) => "n'a pas été retirée",
        (true, false) => "n'ont pas été retirées",
        (false, true) => "ne sera pas retirée",
        (false, false) => "ne seront pas retirées",
    };
    let lines = if kept.len() == 1 {
        "1 ligne".to_owned()
    } else {
        format!("{} lignes", kept.len())
    };
    let mut parts = vec![format!("{lines} {verb}.")];
    let mut groups: IndexMap<&str, Vec<&KeptLine>> = IndexMap::new();
    for k in kept {
        groups.entry(&k.reason).or_default().push(k);
    }
    for (reason, group) in groups {
        let hour = |k: &KeptLine| {
            if k.hour.is_empty() {
                String::new()
            } else {
                format!(" ({})", k.hour)
            }
        };
        let named: Vec<String> = group
            .iter()
            .take(SHOWN as usize)
            .map(|k| format!("« {} »{}", k.line, hour(k)))
            .collect();
        let mut chars = reason.chars();
        let first = chars.next().map(text::upper_char).map(String::from).unwrap_or_default();
        parts.push(format!(
            "{first}{} : {}{}.",
            chars.as_str(),
            named.join(", "),
            others(group.len() - named.len())
        ));
    }
    parts.join(" ")
}
