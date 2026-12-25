//! Piges de démonstration (sans serveur). Porte de `DemoAircheckStore.cs`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, TimeDelta, TimeZone, Timelike};
use radio_contracts::{AircheckDayDto, AircheckHourDto, AircheckSettingsDto, DateTime, aircheck_conventions};

use crate::aircheck_store::AircheckStore;
use crate::error::{Error, Result};
use crate::files::{self, lock};
use crate::runtime::{Progress, blocking, report};

/// Un fichier d'une heure à 128 kb/s : 57,6 Mo.
pub const HOUR_BYTES: i64 = 128_000 / 8 * 3600;
/// MPEG-1 Layer III, 128 kb/s, 48 kHz : 144 * 128000 / 48000.
const FRAME_BYTES: usize = 384;
const FRAMES_PER_SECOND: usize = 48_000 / 1152;

type LocalNow = Arc<dyn Fn() -> NaiveDateTime + Send + Sync>;

/// Six journées plausibles à ~57,6 Mo l'heure (128 kb/s), un trou (serveur relancé), une heure incomplète, l'heure en cours qui grossit avec les minutes. Le téléchargement écrit un petit MP3
/// silencieux (trames valides) par paliers de progression ; l'heure en cours est refusée comme le ferait le serveur. La rétention et la qualité se règlent en mémoire.
pub struct DemoAircheckStore {
    now: LocalNow,
    station_code: String,
    /// Rétention en jours, qualité en kb/s.
    settings: Mutex<(i32, i32)>,
    /// Pause entre deux paliers de progression du téléchargement simulé (0 dans les tests).
    pub step_delay: Duration,
    /// Durée du silence écrit par le téléchargement simulé.
    pub silence_length: Duration,
}

impl Default for DemoAircheckStore {
    fn default() -> Self {
        Self::new("DEMO", || Local::now().naive_local())
    }
}

impl DemoAircheckStore {
    /// `now` : l'heure locale.
    pub fn new(station_code: &str, now: impl Fn() -> NaiveDateTime + Send + Sync + 'static) -> Self {
        DemoAircheckStore {
            now: Arc::new(now),
            station_code: station_code.to_owned(),
            settings: Mutex::new((30, aircheck_conventions::DEFAULT_BITRATE_KBPS)),
            step_delay: Duration::from_millis(150),
            silence_length: Duration::from_secs(2),
        }
    }

    pub fn retention_days(&self) -> i32 {
        lock(&self.settings).0
    }

    pub fn bitrate_kbps(&self) -> i32 {
        lock(&self.settings).1
    }

    fn days(&self, from: NaiveDate, to: NaiveDate) -> Vec<AircheckDayDto> {
        let now = (self.now)();
        let today = now.date();
        (0..6.min(self.retention_days()))
            .map(|back| (back, today - TimeDelta::days(i64::from(back))))
            .filter(|(_, day)| (from..=to).contains(day))
            .map(|(back, day)| {
                let last = if back == 0 { now.hour() } else { 23 };
                let hours = (0..=last)
                    // Trou de deux heures il y a trois jours (serveur relancé à 05h), heure incomplète avant-hier à 14h.
                    .filter(|h| !(back == 3 && matches!(h, 3 | 4)))
                    .map(|h| {
                        let is_recording = back == 0 && h == now.hour();
                        let size_bytes = if back == 2 && h == 14 {
                            640_000
                        } else {
                            size(day, h, is_recording, now)
                        };
                        AircheckHourDto {
                            hour: h as i32,
                            size_bytes,
                            started_utc: Some(local_to_utc(day, h)),
                            is_complete: !is_recording && size_bytes >= 1024 * 1024,
                            is_recording,
                            file_name: aircheck_conventions::file_name(
                                &self.station_code,
                                day,
                                h as i32,
                                aircheck_conventions::DEFAULT_EXTENSION,
                            ),
                        }
                    });
                AircheckDayDto {
                    local_date: day,
                    hours: hours.collect(),
                }
            })
            .collect()
    }

    fn current_settings(&self) -> AircheckSettingsDto {
        let today = (self.now)().date();
        let days = self.days(today - TimeDelta::days(400), today);
        let (retention_days, bitrate_kbps) = *lock(&self.settings);
        AircheckSettingsDto {
            retention_days,
            root_directory: format!("/var/lib/radio-server/logger/{}", self.station_code),
            used_bytes: days.iter().map(AircheckDayDto::total_bytes).sum(),
            free_bytes: 412 * 1024 * 1024 * 1024,
            files_kept: days.iter().map(|d| d.hours.len() as i32).sum(),
            bitrate_kbps,
        }
    }

    async fn write(&self, tmp: PathBuf, progress: Option<&Progress<f64>>) -> Result<()> {
        let frames = ((self.silence_length.as_secs_f64() * FRAMES_PER_SECOND as f64) as usize).max(1);
        let step = (frames / 4).max(1);
        for first in (0..frames).step_by(step) {
            let content = silent_frame().repeat(step.min(frames - first));
            let path = tmp.clone();
            blocking(move || append(&path, &content, first == 0)).await?;
            report(progress, first as f64 / frames as f64);
            if !self.step_delay.is_zero() {
                tokio::time::sleep(self.step_delay).await;
            }
        }
        Ok(())
    }
}

fn append(path: &Path, content: &[u8], first: bool) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(!first).write(true).truncate(first);
    options.open(path)?.write_all(content)
}

/// L'instant d'une heure ronde de ce poste ; une heure sautée au passage à l'heure d'été garde le décalage d'avant, comme .NET.
fn local_to_utc(day: NaiveDate, hour: u32) -> DateTime {
    let local = day.and_hms_opt(hour, 0, 0).expect("heure de 0 à 23");
    let utc = match Local.from_local_datetime(&local) {
        chrono::LocalResult::Single(t) => t.naive_utc(),
        // Heure double en automne : .NET prend l'heure d'hiver, la seconde.
        chrono::LocalResult::Ambiguous(_, standard) => standard.naive_utc(),
        chrono::LocalResult::None => Local
            .from_local_datetime(&(local - TimeDelta::hours(1)))
            .latest()
            .map_or(local, |t| t.naive_utc() + TimeDelta::hours(1)),
    };
    DateTime::new(utc, radio_contracts::DateTimeKind::Utc)
}

fn size(day: NaiveDate, hour: u32, recording: bool, now: NaiveDateTime) -> i64 {
    if recording {
        return (HOUR_BYTES as f64 * f64::from(now.minute() * 60 + now.second()) / 3600.0) as i64 + 4096;
    }
    // `DateOnly.DayNumber` : jours depuis le 1er janvier de l'an 1.
    let day_number = i64::from(day.num_days_from_ce()) - 1;
    let jitter = (day_number * 31 + i64::from(hour) * 17) % 400 - 200; // déterministe, ± 200 Ko
    HOUR_BYTES + jitter * 1024
}

/// Une trame MP3 valide (en-tête MPEG-1 Layer III 128 kb/s 48 kHz stéréo : index de débit 9) au contenu nul : décodée comme du silence.
pub fn silent_frame() -> [u8; FRAME_BYTES] {
    let mut frame = [0; FRAME_BYTES];
    frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x94, 0x04]);
    frame
}

#[async_trait]
impl AircheckStore for DemoAircheckStore {
    async fn list(&self, from: NaiveDate, to: NaiveDate) -> Result<Vec<AircheckDayDto>> {
        Ok(self.days(from, to))
    }

    async fn download(&self, date: NaiveDate, hour: i32, target: &Path, progress: Option<&Progress<f64>>) -> Result<()> {
        let days = self.days(date, date);
        let Some(found) = days.first().and_then(|d| d.hours.iter().find(|h| h.hour == hour)) else {
            return Err(Error::FileNotFound(format!(
                "aucun enregistrement pour le {} à {hour:02}h",
                date.format("%d/%m/%Y")
            )));
        };
        if found.is_recording {
            return Err(Error::InvalidOperation(format!(
                "pige en cours d'enregistrement : l'heure {hour:02}h est encore à l'antenne, elle sera disponible à la prochaine heure ronde"
            )));
        }
        let (target, tmp) = (target.to_path_buf(), files::with_suffix(target, ".part"));
        files::create_parent(&target)?;
        self.write(tmp.clone(), progress).await?;
        blocking(move || std::fs::rename(tmp, target)).await?;
        report(progress, 1.0);
        Ok(())
    }

    async fn settings(&self) -> Result<AircheckSettingsDto> {
        Ok(self.current_settings())
    }

    async fn save_settings(&self, retention_days: i32, bitrate_kbps: Option<i32>) -> Result<AircheckSettingsDto> {
        if !aircheck_conventions::is_valid_retention(retention_days) {
            return Err(Error::InvalidArgument(format!(
                "rétention invalide : entre {} et {} jours",
                aircheck_conventions::MIN_RETENTION_DAYS,
                aircheck_conventions::MAX_RETENTION_DAYS
            )));
        }
        if bitrate_kbps.is_some_and(|kbps| !aircheck_conventions::is_valid_bitrate(kbps)) {
            let choices: Vec<String> = aircheck_conventions::BITRATE_CHOICES.iter().map(i32::to_string).collect();
            return Err(Error::InvalidArgument(format!("qualité invalide : {} kb/s", choices.join(", "))));
        }
        {
            let mut settings = lock(&self.settings);
            settings.0 = retention_days;
            settings.1 = bitrate_kbps.unwrap_or(settings.1);
        }
        Ok(self.current_settings())
    }
}
