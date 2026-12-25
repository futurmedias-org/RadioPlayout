//! Emplacements voice track prevus par l'horloge (complement ADR-0014 du 2026-11-02, contrat 1.13).

use std::ops::Deref;

use radio_automation::air_time;
use radio_contracts::{CuePointsDto, ItemKind, LogHourDto, TimeZone, VoiceDuckDto};
use radio_server_data::{LogEntryRow, LogHourRow, RadioDbContext, Tracked, VoiceOverlayColumns, params};

use super::placement::{hour_of_line, revised_cues};
use super::{Editor, VoiceTrackService, rows_of};
use crate::error::{CoreError, Result};
use crate::scheduling::dotnet::{dm, hm, universal};
use crate::scheduling::log_generator::{PlannedEntry, VoiceSlotRevision, row_cues};
use crate::scheduling::log_loader::time_zone;
use crate::scheduling::scheduling_mapping as mapping;
use crate::scheduling::scheduling_service::{StoredHour, empty_voice_slot};

/// Un emplacement, son heure et le fuseau de la station.
struct Slot {
    stored: StoredHour,
    index: usize,
    tz: TimeZone,
}

impl VoiceTrackService {
    /// Refus previsibles d'un remplissage, sans rien ecrire : ligne inconnue ou qui n'est pas un emplacement ([`CoreError::Argument`]), heure deja chargee dans la playlist
    /// ou commencee ([`CoreError::InvalidOperation`]). Appele avant d'ecrire le fichier d'une prise qui vise un emplacement.
    pub async fn check_slot(&self, station_id: i32, slot_entry_id: i64) -> Result<()> {
        self.load_slot(&mut self.db.context(), station_id, slot_entry_id).await?;
        Ok(())
    }

    /// Remplit un emplacement avec un voice track enregistre : la voix prend sa place (meme ligne, meme position, meme heure fixe eventuelle). La ligne jouable qui precede
    /// l'emplacement dans l'heure (ni commande, ni emplacement vide) recoit les marqueurs revises de la prise (`previous_cues` : segue a l'instant ou la voix commence,
    /// fondu ; fin d'intro ramenee), comme pour une voix libre ; ses marqueurs d'avant sont gardes sur l'emplacement. Reenregistrer = remplir a nouveau : le precedent
    /// retrouve d'abord ses marqueurs d'avant, la prise remplacee n'est plus referencee (la purge la retirera selon ses regles). L'auteur et la date sont ceux du voice
    /// track (« VT par », date d'enregistrement). L'heure est recalculee (departs prevus, duree, ecart, ecrans compris) ; elle n'est pas marquee « modifiée à la main » (sa
    /// structure est celle de l'horloge) mais sa voix enregistree la protege de toute regeneration ; audit tenu.
    #[allow(clippy::too_many_arguments)]
    pub async fn fill_slot(
        &self,
        station_id: i32,
        slot_entry_id: i64,
        voice_track: i64,
        previous_cues: Option<&CuePointsDto>,
        duck: Option<&VoiceDuckDto>,
        by: Option<&str>,
        from: Option<&str>,
    ) -> Result<LogHourDto> {
        let mut db = self.db.context();
        let db = &mut db;
        let Slot { mut stored, index, tz } = self.load_slot(db, station_id, slot_entry_id).await?;
        let vt = self.voice_track(db, station_id, voice_track).await?;
        let rows = &mut stored.lines;
        let replaced = rows[index].media_item_id;

        // 1) Reprise : le precedent retrouve ses marqueurs d'avant la prise remplacee ; la nouvelle prise a ete calee sur eux.
        restore_previous(rows, index);
        // 2) Le precedent jouable de l'heure recoit le segue et le fondu de la prise.
        let mut revision = None;
        if let Some(session) = previous_cues
            && let Some(previous) = previous_audible(rows, index)
        {
            let previous = &mut rows[previous];
            let revised = revised_cues(&row_cues(previous), session, previous.duration_ms)?;
            revision = Some(VoiceSlotRevision {
                entry_id: previous.id,
                segue_ms: previous.segue_ms,
                fade_out_ms: Some(previous.fade_out_ms),
                intro_end_ms: previous.intro_end_ms,
            });
            set_cues(previous, revised.segue_ms, revised.fade_out_ms, revised.intro_end_ms);
        }
        // 3) L'emplacement prend la voix : copie figee du voice track, comme toute ligne de log.
        let slot = &mut rows[index];
        let cues = vt.effective_cues();
        slot.media_item_id = Some(vt.id);
        slot.kind = ItemKind::Voicetrack;
        slot.title.clone_from(&vt.title);
        slot.artist.clone_from(&vt.artist);
        slot.file_path.clone_from(&vt.file_path);
        slot.duration_ms = vt.duration_ms;
        slot.cue_in_ms = cues.cue_in_ms;
        slot.cue_out_ms = cues.cue_out_ms;
        slot.segue_ms = cues.segue_ms;
        slot.intro_end_ms = cues.intro_end_ms;
        slot.outro_start_ms = cues.outro_start_ms;
        slot.fade_out_ms = cues.fade_out_ms.unwrap_or(3000);
        slot.gain_db = cues.gain_db;
        slot.air_length_ms = air_time::line_ms(vt.kind, None, &cues, vt.duration_ms);
        slot.write_duck(duck);
        slot.write_overlay(None);
        VoiceSlotRevision::write(slot, revision.as_ref());
        // L'auteur reste sur le voice track (« VT par … », rendu par la lecture des voix) : la note de la ligne, lue aussi par l'agent de programmation, ne porte pas de nom.
        let recorded = vt.added_at.in_zone(tz);
        slot.note = Some(format!("voice track enregistré le {} à {}", dm(recorded), hm(recorded)));
        let hour = self.save_slot(db, stored, Editor { by, from }).await?;
        tracing::info!(
            "Emplacement voice track {slot_entry_id} rempli par le voice track #{}{} (heure {}, station {station_id}, par {})",
            vt.id,
            replaced.map(|id| format!(" (remplace #{id})")).unwrap_or_default(),
            universal(hour.hour_start_utc),
            by.unwrap_or("opérateur")
        );
        Ok(hour)
    }

    /// Vide un emplacement : il redevient « à enregistrer » (duree nominale, sans fichier), le precedent retrouve ses marqueurs d'avant la prise, la prise retiree n'est
    /// plus referencee (purgeable selon les regles existantes). Emplacement deja vide : rien a faire, l'heure est rendue telle quelle. Memes refus que le remplissage.
    pub async fn clear_slot(&self, station_id: i32, slot_entry_id: i64, by: Option<&str>, from: Option<&str>) -> Result<LogHourDto> {
        let mut db = self.db.context();
        let db = &mut db;
        let Slot { mut stored, index, .. } = self.load_slot(db, station_id, slot_entry_id).await?;
        let Some(removed) = stored.lines[index].media_item_id else {
            return Ok(mapping::log_hour_dto(&stored.into_row()));
        };
        restore_previous(&mut stored.lines, index);
        let slot = &mut stored.lines[index];
        let (empty, position) = (empty_voice_slot(&PlannedEntry::from_row(slot, None)), slot.position);
        mapping::apply_to_row(slot, &empty, position);
        let hour = self.save_slot(db, stored, Editor { by, from }).await?;
        tracing::info!(
            "Emplacement voice track {slot_entry_id} vidé (voice track #{removed} retiré, heure {}, station {station_id}, par {})",
            universal(hour.hour_start_utc),
            by.unwrap_or("opérateur")
        );
        Ok(hour)
    }

    /// Ecrit l'heure d'un emplacement, la recalcule avec ses ecrans et la relit.
    async fn save_slot(&self, db: &mut RadioDbContext, mut stored: StoredHour, editor: Editor<'_>) -> Result<LogHourDto> {
        let id = stored.hour.id;
        editor.touch(&mut stored.hour, (self.now)());
        self.save_hour(db, stored, true).await?;
        let hour = StoredHour::first(db.query::<LogHourRow>().filter("`Id` = ?", params![id])).await?;
        let hour = hour.ok_or_else(|| CoreError::invalid("Sequence contains no elements."))?;
        Ok(mapping::log_hour_dto(&hour.into_row()))
    }

    /// Emplacement, son heure et le fuseau de la station, apres les refus communs.
    async fn load_slot(&self, db: &mut RadioDbContext, station_id: i32, id: i64) -> Result<Slot> {
        let unknown = || CoreError::argument(format!("Ligne de log #{id} inconnue"));
        let stored = hour_of_line(db, station_id, id).await?.ok_or_else(unknown)?;
        let index = rows_of(&stored).position(|r| r.id == id).ok_or_else(unknown)?;
        let row = &stored.lines[index];
        if !row.is_voice_slot() {
            return Err(CoreError::argument(format!(
                "La ligne #{id} (« {} ») n'est pas un emplacement voice track : posez une voix libre avant, après ou pendant elle.",
                row.title
            )));
        }
        let tz = time_zone(db, station_id).await?;
        let local = stored.hour.hour_start_utc.in_zone(tz);
        let label = format!("{} {}", dm(local), hm(local));
        if stored.hour.state != 0 {
            return Err(CoreError::invalid(format!(
                "L'heure de {label} est déjà chargée dans la playlist d'antenne : sa voix ne se prépare plus ici (posez-la dans la playlist)."
            )));
        }
        if stored.hour.hour_start_utc <= (self.now)() {
            return Err(CoreError::invalid(format!(
                "L'heure de {label} est commencée ou passée : sa voix ne se prépare plus."
            )));
        }
        Ok(Slot { stored, index, tz })
    }
}

/// Rang de la ligne jouable qui precede l'emplacement de rang `slot` dans son heure (`rows` dans l'ordre) : ni commande (aucun temps d'antenne), ni emplacement vide ;
/// `None` en tete d'heure.
pub fn previous_audible<R: Deref<Target = LogEntryRow>>(rows: &[R], slot: usize) -> Option<usize> {
    let position = rows[slot].position;
    rows.iter()
        .rposition(|r| r.position < position && !r.is_empty_voice_slot() && !air_time::is_command(r.kind, Some(&r.file_path)))
}

/// Remet sur la ligne revisee par la prise de l'emplacement ses marqueurs d'avant (si elle est toujours dans l'heure), puis oublie la revision.
fn restore_previous(rows: &mut [Tracked<LogEntryRow>], slot: usize) {
    if let Some(revision) = VoiceSlotRevision::read(&rows[slot])
        && let Some(previous) = rows.iter_mut().find(|r| r.id == revision.entry_id)
    {
        set_cues(previous, revision.segue_ms, revision.fade_out_ms, revision.intro_end_ms);
    }
    VoiceSlotRevision::write(&mut rows[slot], None);
}

fn set_cues(row: &mut LogEntryRow, segue_ms: Option<i32>, fade_out_ms: Option<i32>, intro_end_ms: Option<i32>) {
    row.segue_ms = segue_ms;
    row.fade_out_ms = fade_out_ms.unwrap_or(row.fade_out_ms);
    row.intro_end_ms = intro_end_ms;
    row.air_length_ms = air_time::line_ms(row.kind, Some(&row.file_path), &row_cues(row), row.duration_ms);
}
