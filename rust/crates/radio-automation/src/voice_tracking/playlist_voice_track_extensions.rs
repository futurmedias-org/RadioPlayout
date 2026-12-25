//! Porte de `PlaylistVoiceTrackExtensions.cs` : insertion d'un plan de voice track dans une playlist en memoire.

use radio_audio::AudioError;
use radio_contracts::CuePointsDto;

use crate::playlist_model::{EntryRef, EntryStatus, Playlist, PlaylistEntry};
use crate::voice_tracking::voice_track_contracts::VoiceTrackPlanResult;

/// Insere le VT juste apres l'element `previous_entry_id` et applique les marqueurs revises au precedent (remplace par une copie : Id, statut et horodatages sont conserves).
/// Une seule modification de la playlist (un seul evenement `changed`). Seul un precedent encore Queued est remplace : un element Loaded est deja reference par un lecteur de
/// l'[`AutomationEngine`](crate::AutomationEngine) (charge avec ses anciens marqueurs, statut ecrit sur cette ligne) ; le remplacer ferait diverger la playlist du lecteur
/// (rejeu du precedent, auto-armement). Precedent Loaded, Playing ou deja joue : marqueurs intacts, VT insere quand meme avec une note. Un plan sans precedent
/// (`previous_cues` absent : voix « avant B » ancree sur l'element qui precede B) ne touche pas a l'ancre et n'ajoute aucune note. Erreur si l'ancre n'est plus dans la
/// playlist.
pub fn insert_voice_track(playlist: &Playlist, previous_entry_id: i64, plan: &VoiceTrackPlanResult) -> Result<EntryRef, AudioError> {
    let vt = new_entry(playlist, plan);
    playlist.with(|list| {
        let Some(i) = list.iter().position(|e| e.id() == previous_entry_id) else {
            return Err(AudioError::InvalidOperation(format!(
                "L'élément précédent (id {previous_entry_id}) n'est plus dans la playlist."
            )));
        };
        if let Some(revised) = &plan.previous_cues {
            let previous = list[i].snapshot();
            let note = match previous.status {
                EntryStatus::Queued => {
                    let fade_out_ms = revised.fade_out_ms.unwrap_or(previous.fade_out_ms);
                    list[i] = copy_with(previous, revised.clone(), fade_out_ms).into();
                    None
                }
                EntryStatus::Loaded => Some("Précédent déjà chargé dans un lecteur : ses marqueurs n'ont pas été modifiés."),
                _ => Some("Précédent déjà lancé : ses marqueurs n'ont pas été modifiés."),
            };
            if let Some(note) = note {
                vt.update(|vt| {
                    vt.note = Some(match vt.note.as_deref() {
                        None | Some("") => note.to_owned(),
                        Some(existing) => format!("{existing} {note}"),
                    });
                });
            }
        }
        list.insert(i + 1, vt.clone());
        Ok(())
    })?;
    playlist.touch();
    Ok(vt)
}

/// Insere le VT juste avant l'element `next_entry_id` (voix « avant B », sans precedent : le suivant part sous la voix au segue du VT, ses propres marqueurs ne changent pas).
/// Le suivant doit encore etre en attente : deja charge dans un lecteur, lance ou joue, il ne peut plus passer apres une voix (le lecteur de l'automation le tient deja) :
/// erreur explicite, playlist inchangee. Erreur aussi si le suivant n'est plus dans la playlist.
pub fn insert_voice_track_before(playlist: &Playlist, next_entry_id: i64, plan: &VoiceTrackPlanResult) -> Result<EntryRef, AudioError> {
    let vt = new_entry(playlist, plan);
    playlist.with(|list| {
        let refusal = match list.iter().position(|e| e.id() == next_entry_id) {
            None => format!("L'élément suivant (id {next_entry_id}) n'est plus dans la playlist."),
            Some(i) => match list[i].status() {
                EntryStatus::Queued => {
                    list.insert(i, vt.clone());
                    return Ok(());
                }
                status => format!(
                    "« {} » est déjà {} : le voice track ne peut plus passer avant lui.",
                    list[i].title(),
                    if status == EntryStatus::Loaded {
                        "chargé dans un lecteur"
                    } else {
                        "lancé"
                    }
                ),
            },
        };
        Err(AudioError::InvalidOperation(refusal))
    })?;
    playlist.touch();
    Ok(vt)
}

fn new_entry(playlist: &Playlist, plan: &VoiceTrackPlanResult) -> EntryRef {
    let source = plan.voice_track.clone();
    let (cues, fade_out_ms) = (source.cues.clone(), source.fade_out_ms);
    EntryRef::new(PlaylistEntry {
        id: if source.id != 0 { source.id } else { playlist.new_id() },
        status: EntryStatus::Queued,
        ..copy_with(source, cues, fade_out_ms)
    })
}

/// Copie complete : l'origine (log, insertion a la main), l'heure de log, l'ecran et la voix posee pendant la ligne survivent a la revision des marqueurs (avant le 2026-10-01
/// elles etaient perdues : un precedent issu du log devenait « autre »). Seul l'etat de la reprise apres redemarrage reste derriere.
fn copy_with(e: PlaylistEntry, cues: CuePointsDto, fade_out_ms: i32) -> PlaylistEntry {
    PlaylistEntry {
        cues,
        fade_out_ms,
        air_anchor_utc: None,
        air_stopped_at_utc: None,
        ..e
    }
}
