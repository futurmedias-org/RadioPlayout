//! Porte de `PlaylistRetention.cs`.
//!
//! Retention des lignes deja passees dans la playlist d'antenne (retour d'exploitation : « j'ai la playlist depuis minuit ; il faudrait juste l'heure »). La playlist
//! vivante garde l'heure en cours : ses lignes jouees (grisees) puis les lignes a venir, l'heure suivante arrivant vers H:45 par le chargeur. Les lignes jouees des
//! heures precedentes disparaissent au passage de l'heure, et le nombre de lignes jouees gardees dans l'heure est borne (memoire, etat pousse aux postes). L'as-run
//! reste l'historique : rien n'est perdu pour le reporting. Partage par le serveur et le studio local (ADR-0008).

use std::collections::HashSet;

use radio_audio::TimeSpan;
use radio_contracts::{DateTime, DateTimeKind, TimeZone};

use crate::clock::DateTimeSpans;
use crate::playlist_model::{EntryRef, Playlist, PlaylistEntry};

/// Nombre maximal de lignes terminees gardees dans la playlist (une heure de radio en compte rarement plus de 25).
pub const DEFAULT_MAX_PLAYED: usize = 40;

/// Periode de la purge automatique.
pub const PERIOD: TimeSpan = TimeSpan::from_secs(60);

/// Debut (UTC) de l'heure locale en cours dans le fuseau donne : l'instant courant moins ce qui s'est ecoule depuis le debut de l'heure locale. Independant des
/// heures ambigues ou inexistantes du changement d'heure (on soustrait une duree, on ne reconvertit pas une heure locale), et juste pour les fuseaux a decalage non
/// entier (Inde : H:30 UTC).
pub fn hour_start_utc(now_utc: DateTime, time_zone: TimeZone) -> DateTime {
    let since_midnight = now_utc.in_zone(time_zone).time_of_day_ticks();
    let since_hour = TimeSpan::from_ticks(since_midnight % TimeSpan::from_secs(3600).ticks());
    now_utc.with_kind(DateTimeKind::Utc).minus(since_hour)
}

/// Applique la regle : retire les lignes terminees dont la fin (sinon le depart, sinon l'heure planifiee) precede `hour_start_utc`, puis ne garde que les
/// `max_played` dernieres lignes terminees. Une ligne terminee sans aucun horodatage est consideree ancienne. Retourne le nombre de lignes retirees.
pub fn apply(playlist: &Playlist, hour_start_utc: DateTime, max_played: usize) -> usize {
    let mut removed = playlist.remove_played(|e| e.with(ended_at).is_none_or(|t| t < hour_start_utc));
    // Plafond : les lignes terminees restantes, dans l'ordre de la playlist (chronologique), on ne garde que la queue.
    let extra: HashSet<i64> = playlist.with(|list| {
        let done: Vec<i64> = list.iter().filter(|e| e.is_done()).map(EntryRef::id).collect();
        let extra = done.len().saturating_sub(max_played);
        done.into_iter().take(extra).collect()
    });
    if !extra.is_empty() {
        removed += playlist.remove_played(|e| extra.contains(&e.id()));
    }
    removed
}

/// Comme [`apply`], avec l'heure courante et le fuseau de la station.
pub fn apply_now(playlist: &Playlist, now_utc: DateTime, time_zone: TimeZone, max_played: usize) -> usize {
    apply(playlist, hour_start_utc(now_utc, time_zone), max_played)
}

fn ended_at(e: &PlaylistEntry) -> Option<DateTime> {
    e.ended_at_utc.or(e.started_at_utc).or(e.scheduled_at_utc).or(e.fixed_time_utc)
}
