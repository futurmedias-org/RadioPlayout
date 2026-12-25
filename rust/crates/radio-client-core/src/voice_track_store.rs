//! Dépôt d'un voice track valide. Porte de `IVoiceTrackStore.cs`.

use std::fs;
use std::path::{Path, PathBuf, absolute};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::Local;
use radio_automation::voice_tracking::{VoiceTrackPlanResult, VoiceTrackTimeline};
use radio_contracts::{CuePointsDto, DateTime, VoiceOverlayDto, VoiceTrackDto, VoiceTrackPlacementDto, record};

use crate::error::{Error, Result};
use crate::files::lock;
use crate::journal;
use crate::media_store::unsupported;
use crate::runtime::blocking;

/// Envoi du fichier WAV et insertion côté serveur. Le bouchon local sert à la maquette.
#[async_trait]
pub trait VoiceTrackStore: Send + Sync {
    /// Dépose la voix et rend son identifiant. Le chemin du voice track dans `plan` devient celui de la copie durable.
    async fn commit(&self, station_id: i32, previous_entry_id: i64, plan: &mut VoiceTrackPlanResult) -> Result<i64>;

    /// Voix avant / après une ligne d'une heure planifiée : dépôt du fichier et, côté serveur, insertion après `after_log_entry_id` ou avant `before_log_entry_id`. Heure rendue `None` quand
    /// le magasin ne sait pas insérer (bouchon local : l'appelant insère par son magasin de log).
    async fn commit_to_log(
        &self,
        _station_id: i32,
        _plan: &mut VoiceTrackPlanResult,
        _after_log_entry_id: Option<i64>,
        _before_log_entry_id: Option<i64>,
    ) -> Result<VoiceTrackPlacementDto> {
        unsupported("voice track dans une heure planifiée non pris en charge par ce magasin")
    }

    /// Voix posée pendant un élément : dépôt du fichier seul ; la voix rendue porte l'identifiant du voice track et son chemin durable (serveur, ou copie locale). Une voix déjà déposée
    /// (`media_item_id` renseigné) est rendue telle quelle.
    async fn commit_overlay(&self, _station_id: i32, _overlay: &VoiceOverlayDto) -> Result<VoiceOverlayDto> {
        unsupported("voix posée non prise en charge par ce magasin")
    }

    /// Emplacement voice track prévu par l'horloge (contrat 1.13) : dépôt du fichier et remplissage de l'emplacement `slot_log_entry_id` en un appel ; les marqueurs révisés du précédent
    /// (`plan.previous_cues`) s'appliquent à la ligne jouable qui précède l'emplacement.
    async fn commit_to_slot(
        &self,
        _station_id: i32,
        _plan: &mut VoiceTrackPlanResult,
        _slot_log_entry_id: i64,
    ) -> Result<VoiceTrackPlacementDto> {
        unsupported("emplacements voice track non pris en charge par ce magasin")
    }
}

record! {
    /// Chronologie d'une prise, telle que le journal l'écrit.
    pub struct JournalTimeline {
        pub previous_position_at_record_start_ms: Option<i32>,
        pub next_start_offset_in_recording_ms: Option<i32>,
        pub recording_duration_ms: i32,
    }
}

impl From<VoiceTrackTimeline> for JournalTimeline {
    fn from(t: VoiceTrackTimeline) -> Self {
        JournalTimeline {
            previous_position_at_record_start_ms: t.previous_position_at_record_start_ms,
            next_start_offset_in_recording_ms: t.next_start_offset_in_recording_ms,
            recording_duration_ms: t.recording_duration_ms,
        }
    }
}

record! {
    /// Ligne du journal local : ce qui a été validé, où est le fichier, quels marqueurs ont été posés.
    pub struct VoiceTrackJournalEntry {
        pub id: i64,
        pub committed_at_utc: DateTime,
        pub station_id: i32,
        pub previous_entry_id: i64,
        pub file_path: String,
        pub original_file_path: String,
        pub duration_ms: i32,
        pub voice_track_cues: CuePointsDto,
        /// Marqueurs révisés du précédent ; `None` quand la voix se pose seulement avant le suivant.
        pub previous_cues: Option<CuePointsDto>,
        pub timeline: JournalTimeline,
        pub warnings: Vec<String>,
    }
}

/// Bouchon local : copie le WAV dans `<dossier>/vt/<aaaaMMjj-HHmmss>.wav`, journalise le plan en JSON Lines à côté (voicetracks.jsonl) et retourne un identifiant croissant. Le chemin du voice
/// track dans le plan est mis à jour vers la copie durable, pour que la playlist pointe un fichier qui survit au nettoyage des fichiers temporaires.
#[derive(Debug, Clone)]
pub struct LocalVoiceTrackStore(Arc<LocalFiles>);

#[derive(Debug)]
struct LocalFiles {
    directory: PathBuf,
    journal_path: PathBuf,
    next_id: Mutex<i64>,
}

impl LocalVoiceTrackStore {
    pub fn new(directory: impl AsRef<Path>) -> Result<Self> {
        let directory = absolute(directory)?.join("vt");
        let journal_path = directory.join("voicetracks.jsonl");
        fs::create_dir_all(&directory)?;
        let last = journal::read::<VoiceTrackJournalEntry>(&journal_path)?.iter().map(|e| e.id).max();
        Ok(LocalVoiceTrackStore(Arc::new(LocalFiles {
            directory,
            journal_path,
            next_id: Mutex::new(last.unwrap_or(0) + 1),
        })))
    }

    pub fn directory(&self) -> &Path {
        &self.0.directory
    }

    pub fn journal_path(&self) -> &Path {
        &self.0.journal_path
    }

    /// Relit le journal (lignes tronquées ignorées). Pour les tests et le diagnostic.
    pub fn read_all(&self) -> Result<Vec<VoiceTrackJournalEntry>> {
        let _writing = lock(&self.0.next_id);
        Ok(journal::read(&self.0.journal_path)?)
    }

    async fn place(&self, station_id: i32, anchor: i64, plan: &mut VoiceTrackPlanResult) -> Result<VoiceTrackPlacementDto> {
        let id = self.commit(station_id, anchor, plan).await?;
        let vt = &plan.voice_track;
        Ok(VoiceTrackPlacementDto {
            track: VoiceTrackDto {
                media_item_id: id,
                file_path: vt.file_path.clone(),
                duration_ms: vt.duration_ms,
                cues: vt.cues.clone(),
                recorded_at_utc: DateTime::utc_now(),
                recorded_by: String::new(),
                title: vt.title.clone(),
            },
            hour: None,
        })
    }
}

impl LocalFiles {
    /// Copie `entry.original_file_path` dans le dossier des voix et l'inscrit au journal, sous un numéro neuf.
    fn keep(&self, mut entry: VoiceTrackJournalEntry, missing: &str) -> Result<VoiceTrackJournalEntry> {
        if !Path::new(&entry.original_file_path).is_file() {
            return Err(Error::FileNotFound(missing.to_owned()));
        }
        let mut next_id = lock(&self.next_id);
        let target = self.unique_target();
        fs::copy(&entry.original_file_path, &target)?;
        entry.id = *next_id;
        *next_id += 1;
        entry.committed_at_utc = DateTime::utc_now();
        entry.file_path = target.to_string_lossy().into_owned();
        journal::append(&self.journal_path, &entry)?;
        Ok(entry)
    }

    fn unique_target(&self) -> PathBuf {
        let stem = Local::now().format("%Y%m%d-%H%M%S").to_string();
        let mut path = self.directory.join(format!("{stem}.wav"));
        let mut n = 2;
        while path.exists() {
            path = self.directory.join(format!("{stem}-{n}.wav"));
            n += 1;
        }
        path
    }
}

#[async_trait]
impl VoiceTrackStore for LocalVoiceTrackStore {
    async fn commit(&self, station_id: i32, previous_entry_id: i64, plan: &mut VoiceTrackPlanResult) -> Result<i64> {
        let store = self.0.clone();
        let entry = VoiceTrackJournalEntry {
            station_id,
            previous_entry_id,
            original_file_path: plan.voice_track.file_path.clone(),
            duration_ms: plan.voice_track.duration_ms,
            voice_track_cues: plan.voice_track.cues.clone(),
            previous_cues: plan.previous_cues.clone(),
            timeline: plan.timeline.into(),
            warnings: plan.warnings.clone(),
            ..VoiceTrackJournalEntry::default()
        };
        let kept = blocking(move || store.keep(entry, "Fichier du voice track introuvable")).await?;
        plan.voice_track.file_path = kept.file_path;
        Ok(kept.id)
    }

    /// Copie durable et journal ; l'heure n'est pas touchée ici (`hour` vide) : le magasin de log de démonstration insère la ligne.
    async fn commit_to_log(
        &self,
        station_id: i32,
        plan: &mut VoiceTrackPlanResult,
        after_log_entry_id: Option<i64>,
        before_log_entry_id: Option<i64>,
    ) -> Result<VoiceTrackPlacementDto> {
        self.place(station_id, after_log_entry_id.or(before_log_entry_id).unwrap_or(0), plan)
            .await
    }

    /// Emplacement voice track (contrat 1.13, démonstration) : copie durable et journal, comme `commit_to_log` ; l'appelant remplit l'emplacement par son magasin de log
    /// ([`LogStore::fill_voice_slot`](crate::log_store::LogStore::fill_voice_slot)).
    async fn commit_to_slot(
        &self,
        station_id: i32,
        plan: &mut VoiceTrackPlanResult,
        slot_log_entry_id: i64,
    ) -> Result<VoiceTrackPlacementDto> {
        self.place(station_id, slot_log_entry_id, plan).await
    }

    /// Voix posée : copie durable du fichier (prise ou import) dans le dossier des voice tracks, journalisée ; `media_item_id` = numéro local.
    async fn commit_overlay(&self, station_id: i32, overlay: &VoiceOverlayDto) -> Result<VoiceOverlayDto> {
        if overlay.media_item_id.is_some() {
            return Ok(overlay.clone());
        }
        let store = self.0.clone();
        let entry = VoiceTrackJournalEntry {
            station_id,
            original_file_path: overlay.file_path.clone(),
            duration_ms: overlay.duration_ms,
            voice_track_cues: CuePointsDto {
                cue_in_ms: overlay.cue_in_ms,
                cue_out_ms: Some(overlay.cue_out_ms),
                fade_out_ms: Some(0),
                ..CuePointsDto::default()
            },
            timeline: JournalTimeline {
                recording_duration_ms: overlay.duration_ms,
                ..JournalTimeline::default()
            },
            ..VoiceTrackJournalEntry::default()
        };
        let kept = blocking(move || store.keep(entry, "Fichier de la voix introuvable")).await?;
        Ok(VoiceOverlayDto {
            media_item_id: Some(kept.id),
            file_path: kept.file_path,
            ..overlay.clone()
        })
    }
}
