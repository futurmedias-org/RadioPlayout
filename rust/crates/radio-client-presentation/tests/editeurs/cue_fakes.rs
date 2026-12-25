//! Magasin de marqueurs en memoire et pre-ecoute bouchonnee, communs aux editeurs.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use radio_client_core::{
    Error, Result,
    cue_store::{CueAudition, CueStore},
};
use radio_contracts::{CuePointsDto, ManualCuesDto, MediaCueDto, WaveformDto, cue_rules};

/// Element pose avec les seuls marqueurs de l'analyse.
pub fn media(id: i64, title: &str, artist: &str, file: &Path, duration_ms: i32, auto: CuePointsDto) -> MediaCueDto {
    let manual = ManualCuesDto::default();
    MediaCueDto {
        media_item_id: id,
        title: title.to_owned(),
        artist: artist.to_owned(),
        file_path: file.to_string_lossy().into_owned(),
        duration_ms,
        effective: cue_rules::effective(&auto, &manual, duration_ms),
        auto,
        manual,
        loudness_lufs: Some(-14.5),
        replay_gain_db: Some(3.5),
        waveform: Some(WaveformDto {
            duration_ms,
            ms_per_column: 20,
            peaks: vec![0; duration_ms as usize / 20],
        }),
    }
}

/// Un fichier de son qui existe, dans `dir`.
pub fn sound(dir: &Path, name: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, []).unwrap();
    path
}

#[derive(Default)]
struct Held {
    items: HashMap<i64, MediaCueDto>,
    saved: Vec<(i64, ManualCuesDto)>,
    lost: Option<&'static str>,
}

/// Enregistre comme un serveur : marqueurs incoherents refuses.
#[derive(Default)]
pub struct FakeCueStore(Mutex<Held>);

impl FakeCueStore {
    pub fn of(items: impl IntoIterator<Item = MediaCueDto>) -> Arc<Self> {
        let items = items.into_iter().map(|item| (item.media_item_id, item)).collect();
        Arc::new(Self(Mutex::new(Held { items, ..Held::default() })))
    }

    pub fn last_saved(&self) -> Option<ManualCuesDto> {
        self.0.lock().unwrap().saved.last().map(|(_, manual)| manual.clone())
    }

    pub fn saved(&self) -> Vec<(i64, ManualCuesDto)> {
        self.0.lock().unwrap().saved.clone()
    }

    /// Un autre poste a change l'element.
    pub fn change(&self, id: i64, change: impl FnOnce(&mut MediaCueDto)) {
        change(self.0.lock().unwrap().items.get_mut(&id).unwrap());
    }

    /// Le serveur ne repond plus aux lectures.
    pub fn lose(&self, reason: &'static str) {
        self.0.lock().unwrap().lost = Some(reason);
    }
}

#[async_trait]
impl CueStore for FakeCueStore {
    async fn get(&self, media_item_id: i64) -> Result<Option<MediaCueDto>> {
        let held = self.0.lock().unwrap();
        match held.lost {
            Some(reason) => Err(Error::InvalidOperation(reason.to_owned())),
            None => Ok(held.items.get(&media_item_id).cloned()),
        }
    }

    async fn save(&self, media_item_id: i64, manual: &ManualCuesDto) -> Result<MediaCueDto> {
        let mut held = self.0.lock().unwrap();
        let item = held.items.get_mut(&media_item_id).unwrap();
        let effective = cue_rules::effective(&item.auto, manual, item.duration_ms);
        let errors = cue_rules::validate(&effective, item.duration_ms);
        if !errors.is_empty() {
            return Err(Error::InvalidArgument(errors.join(" ")));
        }
        item.manual = manual.clone();
        item.effective = effective;
        let saved = item.clone();
        held.saved.push((media_item_id, manual.clone()));
        Ok(saved)
    }
}

#[derive(Default)]
struct Heard {
    plays: Vec<(String, i32, Option<i32>)>,
    gains: Vec<f32>,
    is_playing: bool,
    position_ms: i32,
    peak: (f32, f32),
    failure: Option<&'static str>,
}

/// Retient ce qui est demande ; la position et la fin se posent a la main.
#[derive(Default)]
pub struct FakeCueAudition(Mutex<Heard>);

impl FakeCueAudition {
    fn with<T>(&self, read: impl FnOnce(&mut Heard) -> T) -> T {
        read(&mut self.0.lock().unwrap())
    }

    /// Debut et fin de la derniere ecoute.
    pub fn last(&self) -> Option<(i32, Option<i32>)> {
        self.with(|heard| heard.plays.last().map(|&(_, start, end)| (start, end)))
    }

    pub fn last_path(&self) -> Option<String> {
        self.with(|heard| heard.plays.last().map(|(path, ..)| path.clone()))
    }

    pub fn last_gain(&self) -> Option<f32> {
        self.with(|heard| heard.gains.last().copied())
    }

    pub fn reaches(&self, position_ms: i32) {
        self.with(|heard| heard.position_ms = position_ms);
    }

    pub fn sounds(&self, peak: (f32, f32)) {
        self.with(|heard| heard.peak = peak);
    }

    pub fn ends(&self) {
        self.with(|heard| heard.is_playing = false);
    }

    pub fn fail(&self, reason: &'static str) {
        self.with(|heard| heard.failure = Some(reason));
    }
}

impl CueAudition for FakeCueAudition {
    fn play(&self, path: &str, start_ms: i32, end_ms: Option<i32>, gain_db: f32) -> Result<()> {
        self.with(|heard| {
            if let Some(reason) = heard.failure {
                return Err(Error::InvalidOperation(reason.to_owned()));
            }
            heard.plays.push((path.to_owned(), start_ms, end_ms));
            heard.gains.push(gain_db);
            heard.is_playing = true;
            heard.position_ms = start_ms;
            Ok(())
        })
    }

    fn stop(&self) {
        self.ends();
    }

    fn is_playing(&self) -> bool {
        self.with(|heard| heard.is_playing)
    }

    fn position_ms(&self) -> i32 {
        self.with(|heard| heard.position_ms)
    }

    fn is_available(&self) -> bool {
        true
    }

    fn peak(&self) -> (f32, f32) {
        self.with(|heard| heard.peak)
    }
}
