use std::{fmt, rc::Rc, sync::Arc};

use radio_automation::{PlaylistEntry, voice_tracking::VoiceTrackPlanResult};
use radio_client_core::{Error, Result, log_store::LogStore, voice_track_store::VoiceTrackStore};
use radio_contracts::{
    LogEntryDto, LogHourDto, TimeZone, VoiceOverlayDto, VoiceSlotFillRequest, VoiceTrackContextDto, VoiceTrackScheduleItemDto,
    VoiceTrackScheduleKind, VoiceTrackScheduleState,
};

use crate::{
    abstractions::background,
    local_time::in_zone,
    view_models::{LogVoicePlacement, LogVoiceTrackRequest, time_text, voice_overlay_text},
};

/// Pose dans le LOG d'une voix validee dans l'enregistreur : le fichier est depose par le magasin de voice tracks, l'heure modifiee revient avec la phrase a
/// ecrire. Un serveur depose et insere en une requete ; en demonstration, l'insertion passe par le magasin du log.
#[derive(Clone)]
pub struct LogVoiceTrackFactory {
    station_id: i32,
    zone: TimeZone,
    log: Arc<dyn LogStore>,
    voice_tracks: Arc<dyn VoiceTrackStore>,
}

/// Voix posee deja deposee : une pose refusee puis revalidee ne depose pas le fichier deux fois.
#[derive(Debug, Default)]
pub struct OverlayDeposit(std::cell::RefCell<Option<(String, VoiceOverlayDto)>>);

impl OverlayDeposit {
    pub fn known(&self, source: &str) -> Option<VoiceOverlayDto> {
        let deposit = self.0.borrow();
        deposit
            .as_ref()
            .filter(|(from, _)| from == source)
            .map(|(_, committed)| committed.clone())
    }

    pub fn keep(&self, source: String, committed: VoiceOverlayDto) {
        self.0.replace(Some((source, committed)));
    }
}

impl fmt::Debug for LogVoiceTrackFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LogVoiceTrackFactory({})", self.station_id)
    }
}

/// Voisin d'un emplacement en element jouable, sans fichier : ses marqueurs seuls.
pub fn context_entry(context: &VoiceTrackContextDto) -> PlaylistEntry {
    PlaylistEntry {
        id: context.log_entry_id,
        media_item_id: context.media_item_id,
        kind: context.kind,
        title: context.title.clone(),
        artist: context.artist.clone(),
        duration_ms: context.duration_ms,
        cues: context.cues.clone(),
        fade_out_ms: context.cues.fade_out_ms.unwrap_or(3000),
        ..PlaylistEntry::default()
    }
}

fn with_warnings(mut message: String, warnings: &[String]) -> String {
    if !warnings.is_empty() {
        message.push(' ');
        message.push_str(&warnings.join(" · "));
    }
    message
}

fn quoted(line: &LogEntryDto) -> String {
    time_text::item_quoted(&line.artist, &line.title)
}

impl LogVoiceTrackFactory {
    pub fn new(station_id: i32, zone: TimeZone, log: Arc<dyn LogStore>, voice_tracks: Arc<dyn VoiceTrackStore>) -> Rc<Self> {
        Rc::new(Self {
            station_id,
            zone,
            log,
            voice_tracks,
        })
    }

    /// Voix avant ou apres une ligne.
    pub async fn commit_free(&self, request: &LogVoiceTrackRequest, mut plan: VoiceTrackPlanResult) -> Result<(LogHourDto, String)> {
        let is_before = request.placement == LogVoicePlacement::Before;
        let (station, line) = (self.station_id, request.line.id);
        let (log, voice_tracks) = (self.log.clone(), self.voice_tracks.clone());
        let (hour, warnings) = background(async move {
            let (after, before) = if is_before { (None, Some(line)) } else { (Some(line), None) };
            let placed = voice_tracks.commit_to_log(station, &mut plan, after, before).await?;
            let hour = match placed.hour {
                Some(hour) => hour,
                None => {
                    let duck = plan.voice_track.duck.as_ref();
                    log.insert_voice_track(station, line, is_before, &placed.track, plan.previous_cues.as_ref(), duck)
                        .await?
                }
            };
            Ok((hour, plan.warnings))
        })
        .await?;
        let place = if is_before { "avant" } else { "après" };
        let message = format!("Voice track posé {place} {} (heure {}).", quoted(&request.line), request.hour_label);
        Ok((hour, with_warnings(message, &warnings)))
    }

    /// Un emplacement se cale sur ce qui s'entend avant et apres lui : sans l'un ni l'autre, il ne s'enregistre pas.
    pub fn check_slot(slot: &VoiceTrackScheduleItemDto) -> Result<()> {
        if slot.kind != VoiceTrackScheduleKind::Slot {
            return Err(Error::InvalidArgument(
                "Seul un emplacement prévu par l'horloge se remplit ici.".to_owned(),
            ));
        }
        if slot.previous.is_none() && slot.next.is_none() {
            return Err(Error::InvalidOperation(
                "rien ne s'entend autour de cet emplacement : la voix n'a rien sur quoi se caler.".to_owned(),
            ));
        }
        Ok(())
    }

    /// Voix d'un emplacement prevu par l'horloge, ou sa reprise.
    pub async fn commit_slot(
        &self,
        slot: &VoiceTrackScheduleItemDto,
        hour_label: &str,
        mut plan: VoiceTrackPlanResult,
    ) -> Result<(LogHourDto, String)> {
        let (station, id) = (self.station_id, slot.log_entry_id);
        let (log, voice_tracks) = (self.log.clone(), self.voice_tracks.clone());
        let (hour, warnings) = background(async move {
            let placed = voice_tracks.commit_to_slot(station, &mut plan, id).await?;
            let hour = match placed.hour {
                Some(hour) => hour,
                None => {
                    let fill = VoiceSlotFillRequest {
                        media_item_id: placed.track.media_item_id,
                        previous_cues: plan.previous_cues,
                        duck: plan.voice_track.duck,
                    };
                    log.fill_voice_slot(station, id, &fill).await?
                }
            };
            Ok((hour, plan.warnings))
        })
        .await?;
        let done = if slot.state == VoiceTrackScheduleState::Recorded {
            "réenregistrée"
        } else {
            "enregistrée"
        };
        let label = slot.label.as_deref().filter(|label| !label.is_empty());
        let label = label.map(|label| format!(" « {label} »")).unwrap_or_default();
        let line = hour.entries.iter().find(|entry| entry.id == id);
        let at = line.map_or_else(
            || hour_label.to_owned(),
            |line| time_text::hour_minute(in_zone(line.scheduled_at_utc, self.zone)),
        );
        let message = format!("Voix {done}{label} à {at} (heure {hour_label}).");
        Ok((hour, with_warnings(message, &warnings)))
    }

    /// Voix posee pendant une ligne. `deposit` se garde d'une validation a l'autre.
    pub async fn commit_overlay(
        &self,
        line: &LogEntryDto,
        mut overlay: VoiceOverlayDto,
        deposit: &OverlayDeposit,
    ) -> Result<(LogHourDto, String)> {
        if overlay.media_item_id.is_none() {
            let committed = match deposit.known(&overlay.file_path) {
                Some(committed) => committed,
                None => {
                    let (store, station, sent) = (self.voice_tracks.clone(), self.station_id, overlay.clone());
                    let committed = background(async move { store.commit_overlay(station, &sent).await }).await?;
                    deposit.keep(overlay.file_path.clone(), committed.clone());
                    committed
                }
            };
            overlay.media_item_id = committed.media_item_id;
            overlay.file_path = committed.file_path;
        }
        let message = format!("Voix posée pendant {} : {}.", quoted(line), voice_overlay_text::badge(&overlay));
        Ok((self.set_overlay(line.id, Some(overlay)).await?, message))
    }

    pub async fn remove_overlay(&self, line: &LogEntryDto) -> Result<(LogHourDto, String)> {
        Ok((self.set_overlay(line.id, None).await?, format!("Voix retirée de {}.", quoted(line))))
    }

    async fn set_overlay(&self, line: i64, overlay: Option<VoiceOverlayDto>) -> Result<LogHourDto> {
        let (log, station) = (self.log.clone(), self.station_id);
        background(async move { log.set_overlay(station, line, overlay.as_ref()).await }).await
    }
}
