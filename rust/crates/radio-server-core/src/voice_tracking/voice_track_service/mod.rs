//! Porte de `VoiceTrackService.cs`.

pub mod files;
mod placement;
mod slots;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::TimeDelta;
use radio_contracts::{
    CuePointsDto, DateTime, DateTimeKind, ItemKind, LogHourDto, RegisterVoiceTrackRequest, VoiceTrackDto, VoiceTrackPlacementDto,
    cue_rules, text, voice_track_conventions,
};
use radio_server_data::{
    Category, MediaItem, RadioDb, RadioDbContext, Station, Tracked, hash_path, normalize_search_text, params, transaction,
};
use radio_server_encoders::UtcNow;
use tokio::io::AsyncRead;

use self::files::{Stored, read_wav_format, safe_segment, try_delete};
use crate::error::{CoreError, Result};
use crate::scheduling::log_loader::to_the_end;
use crate::scheduling::scheduling_service::{HourClaim, StoredHour, claim_or_refuse, retime_main_hours};
use crate::support::{full_path, full_text_path, modified_utc};

pub use slots::previous_audible;

/// Longueur maximale retenue pour le nom de l'auteur (le commentaire est limite a 1024, le texte de recherche a 768).
pub const MAX_RECORDED_BY_LENGTH: usize = 128;

/// Voice tracks cote serveur : le client enregistre un WAV, le serveur le range dans le dossier VT de la station (`<racine>/<code station>/<yyyy>/<MM>/`), en fait un
/// element ordinaire de la mediatheque (nature voice track) et l'insere dans une heure de log planifiee juste apres la ligne visee, en revisant le segue de cette ligne.
/// Aucune table dediee : les VT se reconnaissent a leur nature, la date d'enregistrement est celle de l'ajout, l'auteur est dans le commentaire (« VT par nom »).
/// Ecriture directe (action d'operateur), pas de differe.
///
/// Une heure planifiee se modifie comme par l'editeur de log : prise a la version lue, jamais apres que le chargeur l'a mise dans la playlist.
#[derive(Clone)]
pub struct VoiceTrackService {
    db: RadioDb,
    root: PathBuf,
    now: UtcNow,
}

impl fmt::Debug for VoiceTrackService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VoiceTrackService")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// Qui modifie une heure.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Editor<'a> {
    pub by: Option<&'a str>,
    pub from: Option<&'a str>,
}

impl Editor<'_> {
    /// Audit de l'heure (ADR-0031) : version, auteur, poste, date.
    fn touch(&self, hour: &mut radio_server_data::LogHourRow, now_utc: DateTime) {
        hour.version += 1;
        hour.edited_by = Some(self.by.unwrap_or("opérateur").to_owned());
        hour.edited_from = self.from.map(str::to_owned);
        hour.edited_at_utc = Some(now_utc);
    }
}

/// Une prise recue, avant sa fiche.
struct Take {
    station: Station,
    cues: CuePointsDto,
    recorded_at: DateTime,
    recorded_by: String,
    title: String,
    stored: Stored,
}

impl VoiceTrackService {
    /// `root` : racine des voice tracks (un sous-dossier par station, puis annee et mois).
    pub fn new(db: RadioDb, root: impl AsRef<Path>) -> Self {
        VoiceTrackService {
            db,
            root: full_path(root.as_ref()),
            now: Arc::new(DateTime::utc_now),
        }
    }

    pub fn with_clock(self, now: UtcNow) -> Self {
        VoiceTrackService { now, ..self }
    }

    pub fn root_directory(&self) -> &Path {
        &self.root
    }

    /// Ecrit le fichier et cree la fiche avec les marqueurs manuels du VT.
    ///
    /// `apply_to_previous_media` : par defaut faux. Un voice track modifie l'instance du titre precedent dans le log ou la playlist (son segue avance pour que la voix
    /// couvre la fin), jamais le titre lui-meme en mediatheque : le meme titre rejoue ailleurs sans VT doit garder son segue d'origine. On ne touche a la fiche du
    /// precedent que sur demande explicite de l'appelant (cas d'un habillage dedie, par exemple).
    pub async fn register(
        &self,
        request: &RegisterVoiceTrackRequest,
        wav: impl AsyncRead + Send + Unpin,
        apply_to_previous_media: bool,
    ) -> Result<VoiceTrackDto> {
        let take = self.receive(request, wav).await?;
        let (service, request) = (self.clone(), request.clone());
        to_the_end(async move { service.save(&request, take, apply_to_previous_media).await }).await
    }

    /// Enregistre puis, si la demande vise une ligne de log, insere le VT apres elle (`log_entry_id_before`) ou avant elle (`log_entry_id_after`), avec la baisse sous la
    /// voix, ou remplit un emplacement (`log_entry_id_slot`). Les lignes de playlist ne sont pas traitees ici (playlist en memoire, cote antenne). Une fois la prise recue,
    /// le geste va au bout meme si le poste se deconnecte.
    pub async fn register_and_insert(
        &self,
        request: &RegisterVoiceTrackRequest,
        wav: impl AsyncRead + Send + Unpin,
        apply_to_previous_media: bool,
        by: Option<&str>,
        from: Option<&str>,
    ) -> Result<VoiceTrackPlacementDto> {
        if let Some(slot) = request.log_entry_id_slot {
            // Emplacement (contrat 1.13) : verifie avant d'ecrire le fichier, pour ne pas laisser de voice track orphelin sur un refus previsible.
            let anchors = [
                request.log_entry_id_before,
                request.log_entry_id_after,
                request.playlist_entry_id_before,
                request.playlist_entry_id_after,
            ];
            if anchors.iter().any(Option::is_some) {
                return Err(CoreError::argument(
                    "Un voice track remplit un emplacement ou se pose avant / après une ligne, pas les deux.",
                ));
            }
            self.check_slot(request.station_id, slot).await?;
        }
        let take = self.receive(request, wav).await?;
        let (service, request) = (self.clone(), request.clone());
        let (by, from) = (by.map(str::to_owned), from.map(str::to_owned));
        to_the_end(async move {
            let track = service.save(&request, take, apply_to_previous_media).await?;
            let hour = service.place(&request, track.media_item_id, by.as_deref(), from.as_deref()).await?;
            Ok(VoiceTrackPlacementDto { track, hour })
        })
        .await
    }

    async fn place(&self, r: &RegisterVoiceTrackRequest, track: i64, by: Option<&str>, from: Option<&str>) -> Result<Option<LogHourDto>> {
        let (station, previous, duck) = (r.station_id, r.previous_cues.as_ref(), r.duck.as_ref());
        if let Some(slot) = r.log_entry_id_slot {
            Ok(Some(self.fill_slot(station, slot, track, previous, duck, by, from).await?))
        } else if let Some(before) = r.log_entry_id_before {
            self.insert_into_log(station, before, track, previous, duck, by, from).await
        } else if let Some(after) = r.log_entry_id_after {
            self.insert_before_in_log(station, after, track, duck, by, from).await
        } else {
            Ok(None)
        }
    }

    /// Verifie la demande et range le fichier recu.
    async fn receive(&self, request: &RegisterVoiceTrackRequest, wav: impl AsyncRead + Send + Unpin) -> Result<Take> {
        if request.duration_ms <= 0 {
            return Err(CoreError::argument("La durée du voice track doit être positive."));
        }
        if text::is_blank(Some(&request.recorded_by)) {
            return Err(CoreError::argument("L'auteur du voice track est obligatoire."));
        }
        // Demande sans marqueurs : la prise entiere.
        let mut cues = request.cues.clone();
        if cues == CuePointsDto::default() {
            cues.cue_out_ms = Some(request.duration_ms);
        }
        let errors = cue_rules::validate(&cues, request.duration_ms);
        if !errors.is_empty() {
            return Err(CoreError::argument(format!(
                "Marqueurs du voice track incohérents : {}",
                errors.join(" ")
            )));
        }
        let mut db = self.db.context();
        let station = db
            .query::<Station>()
            .filter("`Id` = ?", params![request.station_id])
            .first()
            .await?;
        let station = station.ok_or_else(|| CoreError::argument(format!("Station #{} inconnue", request.station_id)))?;
        let recorded_at = match request.recorded_at_utc {
            at if at == DateTime::default() => (self.now)(),
            at => at.with_kind(DateTimeKind::Utc),
        };
        // Auteur borne : il alimente le commentaire (1024) et le texte de recherche (768), une valeur aberrante ne doit pas faire echouer l'ecriture sur MariaDB.
        let recorded_by = text::truncate(request.recorded_by.trim(), MAX_RECORDED_BY_LENGTH).to_owned();
        let title = match request.title.trim() {
            "" => format!("Voice track {} UTC", recorded_at.naive().format("%Y-%m-%d %H:%M")),
            title => text::truncate(title, 256).to_owned(),
        };
        let month = recorded_at.naive().format("%Y/%m").to_string();
        let directory = self.root.join(safe_segment(&station.code, "station")).join(month);
        let stored = files::store(&directory, recorded_at, &request.file_name, wav).await?;
        Ok(Take {
            station,
            cues,
            recorded_at,
            recorded_by,
            title,
            stored,
        })
    }

    /// Cree la fiche d'une prise ; si la base refuse, le fichier ne reste pas orphelin.
    async fn save(&self, request: &RegisterVoiceTrackRequest, take: Take, apply_to_previous_media: bool) -> Result<VoiceTrackDto> {
        let Take {
            station,
            cues,
            recorded_at,
            recorded_by,
            title,
            stored,
        } = take;
        let format = read_wav_format(&stored.path);
        let file_path = full_text_path(&stored.path);
        let mut db = self.db.context();
        let vt = db.query::<Category>().filter(
            "`StationId` = ? AND `Code` = ?",
            params![station.id, voice_track_conventions::CATEGORY_CODE],
        );
        let category_id = vt.order_by("`Id`").column::<i32>("`Id`").await?;
        let now = (self.now)();
        let artist = voice_track_conventions::ARTIST;
        let mut item = MediaItem {
            station_id: station.id,
            category_id,
            kind: ItemKind::Voicetrack,
            file_path_hash: hash_path(&file_path),
            file_path,
            file_size: stored.size,
            file_modified_at: modified_utc(&stored.path)?,
            search_text: normalize_search_text(&[Some(&title), Some(artist), Some(&recorded_by)]),
            title,
            artist: artist.to_owned(),
            comment: Some(voice_track_conventions::comment(&recorded_by)),
            duration_ms: request.duration_ms,
            sample_rate: format.sample_rate,
            channels: format.channels,
            codec: Some("wav".to_owned()),
            bitrate_kbps: format.bitrate_kbps(),
            cue_in_ms: Some(cues.cue_in_ms),
            cue_out_ms: cues.cue_out_ms,
            segue_ms: cues.segue_ms,
            fade_out_ms: cues.fade_out_ms,
            fade_in_ms: cues.fade_in_ms,
            intro_end_ms: cues.intro_end_ms,
            outro_start_ms: cues.outro_start_ms,
            gain_override_db: (cues.gain_db != 0.0).then_some(cues.gain_db.into()),
            added_at: recorded_at,
            updated_at: now,
            ..MediaItem::default()
        };
        // Marqueurs du precedent : seulement sur demande explicite.
        let mut previous = None;
        if let (true, Some(id), Some(cues)) = (apply_to_previous_media, request.previous_media_item_id, &request.previous_cues) {
            let one = db
                .query::<MediaItem>()
                .filter("`Id` = ? AND `StationId` = ?", params![id, station.id]);
            previous = one.tracked_first().await?;
            match &mut previous {
                None => tracing::warn!("Voice track : élément précédent #{id} introuvable, marqueurs non appliqués"),
                Some(previous) => {
                    previous.segue_ms = cues.segue_ms;
                    previous.fade_out_ms = cues.fade_out_ms;
                    previous.updated_at = now;
                }
            }
        }
        let mut save = db.save();
        save.add(&mut item).update_range(previous.as_mut_slice());
        save.commit().await?;
        stored.file.keep();
        tracing::info!(
            "Voice track #{} enregistré pour {} par {recorded_by} : {} ({} ms)",
            item.id,
            station.code,
            item.file_path,
            item.duration_ms
        );
        Ok(to_dto(&item))
    }

    /// Le voice track `id` de la station.
    async fn voice_track(&self, db: &mut RadioDbContext, station_id: i32, id: i64) -> Result<MediaItem> {
        let vt = db
            .query::<MediaItem>()
            .filter("`Id` = ? AND `StationId` = ?", params![id, station_id])
            .first()
            .await?;
        let vt = vt.ok_or_else(|| CoreError::argument(format!("Voice track #{id} introuvable pour cette station")))?;
        if vt.kind != ItemKind::Voicetrack {
            return Err(CoreError::argument(format!("L'élément #{id} n'est pas un voice track")));
        }
        Ok(vt)
    }

    /// Ecrit une heure planifiee retouchee, seulement si elle est encore telle qu'elle a ete lue : ni modifiee par un autre poste, ni prise par le chargeur. `retime` :
    /// departs prevus, duree, ecart et conflits de duree recalcules avec les ecrans, dans la meme ecriture.
    async fn save_hour(&self, db: &mut RadioDbContext, stored: StoredHour, retime: bool) -> Result<StoredHour> {
        let read = stored.hour.original();
        let (id, station_id, start, version) = (read.id, read.station_id, read.hour_start_utc, read.version);
        transaction!(db, {
            claim_or_refuse(db, id, "L'heure", HourClaim::Planned(Some(version))).await?;
            let mut copy = stored.clone();
            let mut save = db.save();
            copy.stage(&mut save);
            save.commit().await?;
            if retime {
                retime_main_hours(
                    db,
                    station_id,
                    start,
                    start + TimeDelta::hours(1),
                    &Default::default(),
                    (self.now)(),
                )
                .await?;
            }
            Ok::<_, CoreError>(copy)
        })
    }

    /// Supprime les voice tracks plus vieux que la retention qui ne sont plus references (log, playlist, creneau d'horloge ou cas d'un creneau Condition), et leurs
    /// fichiers. Seuls les fichiers ranges sous la racine VT sont concernes : un element voice track issu d'un scan pointe vers la mediatheque de l'utilisateur et ne doit
    /// jamais etre efface par la purge. Retourne le nombre supprime.
    pub async fn purge(&self, station_id: i32, older_than: TimeDelta) -> Result<usize> {
        if older_than < TimeDelta::zero() {
            return Err(CoreError::argument(
                "Specified argument was out of the range of valid values. (Parameter 'olderThan')",
            ));
        }
        let cutoff = (self.now)() - older_than;
        let stale = "`StationId` = ? AND `Kind` = ? AND `AddedAt` < ? \
             AND NOT EXISTS (SELECT 1 FROM `LogEntries` e WHERE e.`MediaItemId` = `MediaItems`.`Id` OR e.`OverlayMediaItemId` = `MediaItems`.`Id`) \
             AND NOT EXISTS (SELECT 1 FROM `PlaylistEntries` p WHERE p.`MediaItemId` = `MediaItems`.`Id` OR p.`OverlayMediaItemId` = `MediaItems`.`Id`) \
             AND NOT EXISTS (SELECT 1 FROM `ClockSlots` s WHERE s.`MediaItemId` = `MediaItems`.`Id`) \
             AND NOT EXISTS (SELECT 1 FROM `ClockSlotBranches` b WHERE b.`MediaItemId` = `MediaItems`.`Id`)";
        let mut db = self.db.context();
        let stale = db
            .query::<MediaItem>()
            .filter(stale, params![station_id, ItemKind::Voicetrack.value(), cutoff])
            .to_list()
            .await?;
        if stale.is_empty() {
            return Ok(0);
        }
        // Le fichier d'abord : s'il resiste, la ligne reste et on reessaiera a la prochaine purge.
        let gone: Vec<MediaItem> = stale
            .into_iter()
            .filter(|m| self.is_under_root(&m.file_path) && try_delete(Path::new(&m.file_path)))
            .collect();
        let mut save = db.save();
        save.remove_range(&gone);
        save.commit().await?;
        tracing::info!(
            "Purge des voice tracks station {station_id} : {} supprimé(s) (plus vieux que {} j, non référencés)",
            gone.len(),
            older_than.num_days()
        );
        Ok(gone.len())
    }

    /// Voice tracks enregistres dans [from, to[, du plus ancien au plus recent.
    pub async fn list(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime) -> Result<Vec<VoiceTrackDto>> {
        let recorded = "`StationId` = ? AND `Kind` = ? AND `AddedAt` >= ? AND `AddedAt` < ?";
        let mut db = self.db.context();
        let recorded = db
            .query::<MediaItem>()
            .filter(recorded, params![station_id, ItemKind::Voicetrack.value(), from_utc, to_utc]);
        let rows = recorded.order_by("`AddedAt`, `Id`").to_list().await?;
        Ok(rows.iter().map(to_dto).collect())
    }

    /// Vrai si le chemin est range sous la racine VT (insensible a la casse sous Windows).
    pub fn is_under_root(&self, path: &str) -> bool {
        if text::is_blank(Some(path)) {
            return false;
        }
        let full = full_path(Path::new(path));
        if cfg!(windows) {
            let lower = |p: &Path| PathBuf::from(full_text_path(p).to_lowercase());
            let (full, root) = (lower(&full), lower(&self.root));
            full != root && full.starts_with(root)
        } else {
            full != self.root && full.starts_with(&self.root)
        }
    }
}

pub fn to_dto(m: &MediaItem) -> VoiceTrackDto {
    VoiceTrackDto {
        media_item_id: m.id,
        file_path: m.file_path.clone(),
        duration_ms: m.duration_ms,
        cues: m.effective_cues(),
        recorded_at_utc: m.added_at.with_kind(DateTimeKind::Utc),
        recorded_by: voice_track_conventions::recorded_by_from_comment(m.comment.as_deref()).to_owned(),
        title: m.title.clone(),
    }
}

/// Lignes d'une heure, dans l'ordre.
fn rows_of(stored: &StoredHour) -> impl Iterator<Item = &radio_server_data::LogEntryRow> {
    stored.lines.iter().map(|r: &Tracked<_>| &**r)
}
