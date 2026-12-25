use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{LocalResult, NaiveDate, NaiveDateTime, TimeDelta, TimeZone as _, Timelike as _, Utc};
use radio_contracts::{
    AircheckDayDto, AircheckHourDto, AudioLoggerStatusDto, DateTime, DateTimeKind, StreamCodec, TimeZone, aircheck_conventions,
};

use crate::support::{full_path, lock, with_path};

/// Une heure de pige sur le disque, telle que le catalogue la voit.
#[derive(Debug, Clone, PartialEq)]
pub struct AircheckLocalHour {
    pub date: NaiveDate,
    pub hour: i32,
    pub path: PathBuf,
    pub size_bytes: i64,
    pub last_write_utc: DateTime,
}

/// Etat du logger d'antenne, s'il y en a un.
pub type LoggerStatus = Arc<dyn Fn() -> Option<AudioLoggerStatusDto> + Send + Sync>;

/// Taille des objets du stockage distant, par (date, heure).
pub type RemoteSizes = Arc<HashMap<(NaiveDate, i32), i64>>;

/// Fournisseur des heures distantes ; `None` : pas de stockage distant.
pub type RemoteHours = Arc<dyn Fn() -> Option<RemoteSizes> + Send + Sync>;

/// Catalogue des piges : lit l'arborescence du logger d'antenne (<racine>/<station>/<aaaa-MM-jj>/<HH>.<ext>) sans rien ecrire, marque l'heure en
/// cours (fichier encore ecrit) et mesure l'occupation. Independant du logger lui-meme : les fichiers des lancements precedents restent listables
/// quand il est arrete ou desactive ; l'etat du logger vient d'une fonction.
///
/// Les heures qui ne sont plus que sur le stockage S3 ([`set_remote_hours`](Self::set_remote_hours), ADR-0057) se lisent de la meme facon : un
/// appelant ne voit pas la difference. La taille exacte de l'objet tient lieu de taille de fichier (seuil [`PLAUSIBLE_HOUR_BYTES`], cache du
/// poste) ; la duree, le poste la lit dans le fichier qu'il recoit.
///
/// Un dossier illisible rend une erreur, sauf mention contraire.
pub struct AircheckCatalog {
    root_directory: PathBuf,
    station_code: String,
    time_zone: TimeZone,
    extension: &'static str,
    content_type: &'static str,
    status: LoggerStatus,
    remote_hours: Mutex<Option<RemoteHours>>,
}

/// En dessous de cette taille, une heure achevee est declaree incomplete (~2 min a 64 kb/s : serveur relance en cours d'heure, encodeur tombe).
pub const PLAUSIBLE_HOUR_BYTES: i64 = 1024 * 1024;

impl AircheckCatalog {
    pub fn new(
        root_directory: impl Into<PathBuf>,
        station_code: &str,
        time_zone: TimeZone,
        codec: StreamCodec,
        status: Option<LoggerStatus>,
    ) -> Self {
        let (extension, content_type) = match codec {
            StreamCodec::Aac => (".aac", "audio/aac"),
            StreamCodec::Opus | StreamCodec::Flac => (".ogg", "audio/ogg"),
            _ => (".mp3", "audio/mpeg"),
        };
        AircheckCatalog {
            root_directory: root_directory.into(),
            station_code: station_code.to_owned(),
            time_zone,
            extension,
            content_type,
            status: status.unwrap_or_else(|| Arc::new(|| None)),
            remote_hours: Mutex::new(None),
        }
    }

    pub fn root_directory(&self) -> &Path {
        &self.root_directory
    }

    pub fn station_code(&self) -> &str {
        &self.station_code
    }

    /// Heures presentes sur le stockage S3, avec la taille de leur objet (ADR-0057). Lu en memoire : ni la liste ni la fiche d'une heure
    /// n'attendent le reseau. Le fichier local, quand il existe, l'emporte.
    pub fn set_remote_hours(&self, hours: Option<RemoteHours>) {
        *lock(&self.remote_hours) = hours;
    }

    fn remote(&self) -> Option<RemoteSizes> {
        let hours = lock(&self.remote_hours).clone();
        hours.and_then(|hours| hours())
    }

    /// Dossier des piges de la station : <racine>/<station>.
    pub fn station_directory(&self) -> PathBuf {
        self.root_directory.join(&self.station_code)
    }

    pub fn time_zone(&self) -> TimeZone {
        self.time_zone
    }

    pub fn extension(&self) -> &'static str {
        self.extension
    }

    pub fn content_type(&self) -> &'static str {
        self.content_type
    }

    pub fn path_for(&self, date: NaiveDate, hour: i32) -> PathBuf {
        self.station_directory()
            .join(date.format("%Y-%m-%d").to_string())
            .join(format!("{}{}", self.stem_for(date, hour), self.extension))
    }

    /// Heure de l'horloge qui revient ce jour-la (passage a l'heure d'hiver) ; son second passage porte le numero [`aircheck_conventions::REPEATED_HOUR`].
    pub fn repeated_hour(&self, date: NaiveDate) -> Option<i32> {
        repeated_hour(date, self.time_zone)
    }

    /// Nom de fichier d'une heure, sans extension.
    pub fn stem_for(&self, date: NaiveDate, hour: i32) -> String {
        stem_for(date, hour, self.time_zone)
    }

    /// Le jour et l'heure de pige d'un instant.
    pub fn hour_at(&self, utc: DateTime) -> (NaiveDate, i32) {
        hour_at(utc, self.time_zone)
    }

    /// « 02h », « 02h bis » pour l'heure repetee.
    pub fn hour_label(&self, date: NaiveDate, hour: i32) -> String {
        match self.repeated_hour(date) {
            Some(repeated) if hour == aircheck_conventions::REPEATED_HOUR => format!("{repeated:02}h bis"),
            _ => format!("{hour:02}h"),
        }
    }

    /// Nom propose au telechargement : « RADIO_2026-09-23_21h.mp3 ».
    pub fn download_name(&self, date: NaiveDate, hour: i32) -> String {
        match self.repeated_hour(date) {
            Some(repeated) if hour == aircheck_conventions::REPEATED_HOUR => {
                aircheck_conventions::repeated_file_name(&self.station_code, date, repeated, self.extension)
            }
            _ => aircheck_conventions::file_name(&self.station_code, date, hour, self.extension),
        }
    }

    /// Date locale (fuseau de la station) de l'instant donne.
    pub fn local_date(&self, utc: DateTime) -> NaiveDate {
        utc.in_zone(self.time_zone).date()
    }

    /// Le fichier que le logger ecrit en ce moment ; `None` sans logger.
    pub fn current_file(&self) -> Option<String> {
        (self.status)()?.current_file
    }

    /// Vrai si le chemin est le fichier que le logger ecrit en ce moment.
    pub fn is_current(&self, path: &Path) -> bool {
        self.current_file().is_some_and(|current| same_path(Path::new(&current), path))
    }

    /// Taille de l'objet distant d'une heure qui n'est plus sur le disque ; `None` si l'heure est locale ou inconnue du stockage distant.
    pub fn remote_only_size(&self, date: NaiveDate, hour: i32) -> Option<i64> {
        let size = *self.remote()?.get(&(date, hour))?;
        (!self.path_for(date, hour).is_file()).then_some(size)
    }

    /// Dossiers-jours de la station ; aucun si la station n'a encore rien enregistre.
    fn day_directories(&self) -> io::Result<Vec<(NaiveDate, PathBuf)>> {
        let station = self.station_directory();
        if !station.is_dir() {
            return Ok(Vec::new());
        }
        let mut days = Vec::new();
        for entry in with_path(&station, std::fs::read_dir(&station))? {
            let path = with_path(&station, entry)?.path();
            if let Some(day) = day_of(&path).filter(|_| path.is_dir()) {
                days.push((day, path));
            }
        }
        Ok(days)
    }

    /// Fichiers-heures d'un dossier-jour : deux chiffres (ou un seul) au plus 23, « 02b » pour l'heure repetee, et l'extension du catalogue.
    fn hour_files(&self, date: NaiveDate, directory: &Path) -> io::Result<Vec<(i32, PathBuf)>> {
        let mut files = Vec::new();
        for entry in with_path(directory, std::fs::read_dir(directory))? {
            let path = with_path(directory, entry)?.path();
            if let Some(hour) = self.hour_of(date, &path).filter(|_| !path.is_dir()) {
                files.push((hour, path));
            }
        }
        Ok(files)
    }

    fn hour_of(&self, date: NaiveDate, path: &Path) -> Option<i32> {
        let stem = path.file_name()?.to_str()?.strip_suffix(self.extension)?;
        // « 02b » n'a de sens que le jour ou 02h revient.
        hour_of_stem(stem).filter(|&hour| hour < aircheck_conventions::REPEATED_HOUR || self.stem_for(date, hour) == stem)
    }

    /// Heures presentes sur le disque, la plus ancienne en premier. Illisible : ignoree a ce tour, reprise au suivant.
    pub fn local_hours(&self) -> io::Result<Vec<AircheckLocalHour>> {
        let mut hours = Vec::new();
        for (date, directory) in self.day_directories()? {
            for (hour, path) in self.hour_files(date, &directory).unwrap_or_default() {
                let Ok(info) = path.metadata() else { continue };
                let Ok(written) = info.modified() else { continue };
                hours.push(AircheckLocalHour {
                    date,
                    hour,
                    path,
                    size_bytes: info.len() as i64,
                    last_write_utc: DateTime::new(chrono::DateTime::<Utc>::from(written).naive_utc(), DateTimeKind::Utc),
                });
            }
        }
        hours.sort_by_key(|h| (h.date, h.hour));
        Ok(hours)
    }

    /// Journees de `from` a `to` incluses qui ont au moins un fichier, la plus recente en premier ; heures croissantes dans la journee.
    pub fn list(&self, from: NaiveDate, to: NaiveDate) -> io::Result<Vec<AircheckDayDto>> {
        let mut by_day: BTreeMap<NaiveDate, Vec<AircheckHourDto>> = BTreeMap::new();
        let days = self.day_directories()?;
        let status = (self.status)();
        for (day, directory) in days {
            if day < from || day > to {
                continue;
            }
            let mut hours = Vec::new();
            for (hour, path) in self.hour_files(day, &directory)? {
                hours.extend(self.describe(day, hour, &path, status.as_ref()));
            }
            if !hours.is_empty() {
                by_day.insert(day, hours);
            }
        }
        for (&(day, hour), &size) in self.remote().iter().flat_map(|remote| remote.iter()) {
            if day < from || day > to {
                continue;
            }
            let hours = by_day.entry(day).or_default();
            if hours.iter().all(|h| h.hour != hour) {
                hours.push(self.describe_remote(day, hour, size));
            }
        }
        Ok(by_day
            .into_iter()
            .rev()
            .map(|(local_date, mut hours)| {
                hours.sort_by_key(|h| h.hour);
                AircheckDayDto { local_date, hours }
            })
            .collect())
    }

    /// La pige d'une heure donnee, ou `None` si le fichier n'existe pas.
    pub fn find(&self, date: NaiveDate, hour: i32) -> Option<AircheckHourDto> {
        if !(0..=aircheck_conventions::REPEATED_HOUR).contains(&hour) {
            return None;
        }
        let path = self.path_for(date, hour);
        if path.is_file() {
            return self.describe(date, hour, &path, (self.status)().as_ref());
        }
        let size = *self.remote()?.get(&(date, hour))?;
        Some(self.describe_remote(date, hour, size))
    }

    /// Une heure seulement sur le stockage distant : achevee par construction (on n'y envoie que des fichiers fermes), meme seuil de plausibilite
    /// qu'un fichier local.
    fn describe_remote(&self, day: NaiveDate, hour: i32, size: i64) -> AircheckHourDto {
        AircheckHourDto {
            hour,
            size_bytes: size,
            started_utc: self.hour_start_utc(day, hour),
            is_complete: size >= PLAUSIBLE_HOUR_BYTES,
            is_recording: false,
            file_name: self.download_name(day, hour),
        }
    }

    fn describe(&self, day: NaiveDate, hour: i32, path: &Path, status: Option<&AudioLoggerStatusDto>) -> Option<AircheckHourDto> {
        let size = path.metadata().ok()?.len() as i64;
        let writing = status.filter(|s| s.current_file.as_deref().is_some_and(|current| same_path(Path::new(current), path)));
        Some(AircheckHourDto {
            hour,
            size_bytes: size,
            started_utc: writing
                .and_then(|s| s.current_file_started_utc)
                .or_else(|| self.hour_start_utc(day, hour)),
            is_complete: writing.is_none() && size >= PLAUSIBLE_HOUR_BYTES,
            is_recording: writing.is_some(),
            file_name: self.download_name(day, hour),
        })
    }

    /// Debut de l'heure locale en UTC ; heure sautee au changement d'heure : l'heure suivante ; heure doublee : son premier ou son second passage.
    fn hour_start_utc(&self, day: NaiveDate, hour: i32) -> Option<DateTime> {
        let repeated = hour == aircheck_conventions::REPEATED_HOUR;
        let clock = if repeated { self.repeated_hour(day)? } else { hour };
        let local = day.and_hms_opt(u32::try_from(clock).ok()?, 0, 0)?;
        match self.time_zone.from_local_datetime(&local) {
            LocalResult::Ambiguous(first, _) if !repeated && self.repeated_hour(day) == Some(clock) => {
                Some(DateTime::new(first.naive_utc(), DateTimeKind::Utc))
            }
            _ => station_time_to_utc(local, self.time_zone).or_else(|| station_time_to_utc(local + TimeDelta::hours(1), self.time_zone)),
        }
    }

    /// Octets et nombre de fichiers-heures sous le dossier de la station (toutes journees confondues), sur ce disque : le stockage distant n'occupe
    /// pas le serveur.
    pub fn usage(&self) -> io::Result<(i64, i32)> {
        let (mut bytes, mut files) = (0, 0);
        for (date, directory) in self.day_directories()? {
            for (_, path) in self.hour_files(date, &directory)? {
                if let Ok(info) = path.metadata() {
                    bytes += info.len() as i64;
                    files += 1;
                }
            }
        }
        Ok((bytes, files))
    }

    /// Espace libre du volume qui porte la racine ; -1 si inconnu.
    pub fn free_bytes(&self) -> i64 {
        free_bytes_for(&self.root_directory)
    }
}

/// Le meme fichier, une fois les chemins rendus absolus.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let (a, b) = (full_path(a), full_path(b));
    if cfg!(windows) {
        a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
    } else {
        a == b
    }
}

/// Jour d'un dossier « aaaa-MM-jj ».
pub(crate) fn day_of(directory: &Path) -> Option<NaiveDate> {
    radio_contracts::time::parse_date(directory.file_name()?.to_str()?)
}

/// Les deux passages d'une heure d'horloge, quand elle revient en entier.
fn both_passes(local: NaiveDateTime, zone: TimeZone) -> Option<(NaiveDateTime, NaiveDateTime)> {
    match zone.from_local_datetime(&local) {
        LocalResult::Ambiguous(first, second) => {
            let (first, second) = (first.naive_utc(), second.naive_utc());
            (second - first == TimeDelta::hours(1)).then_some((first, second))
        }
        _ => None,
    }
}

fn repeated_hour(date: NaiveDate, zone: TimeZone) -> Option<i32> {
    (0..24)
        .find(|&hour| date.and_hms_opt(hour, 0, 0).is_some_and(|local| both_passes(local, zone).is_some()))
        .and_then(|hour| i32::try_from(hour).ok())
}

pub(crate) fn hour_at(utc: DateTime, zone: TimeZone) -> (NaiveDate, i32) {
    let local = utc.in_zone(zone).naive();
    let is_second = both_passes(local, zone).is_some_and(|(_, second)| second == utc.naive());
    let hour = if is_second {
        aircheck_conventions::REPEATED_HOUR
    } else {
        local.hour() as i32
    };
    (local.date(), hour)
}

/// Nom de fichier d'une heure, sans extension : « 02 », « 02b » pour l'heure repetee.
pub(crate) fn stem_for(date: NaiveDate, hour: i32, zone: TimeZone) -> String {
    match repeated_hour(date, zone) {
        Some(repeated) if hour == aircheck_conventions::REPEATED_HOUR => format!("{repeated:02}b"),
        _ => format!("{hour:02}"),
    }
}

/// L'heure d'un nom de fichier : un ou deux chiffres, au plus 23, ou deux chiffres et « b ».
pub fn hour_of_stem(stem: &str) -> Option<i32> {
    let (digits, repeated) = stem.strip_suffix('b').map_or((stem, false), |digits| (digits, true));
    let is_sized = if repeated {
        digits.len() == 2
    } else {
        matches!(digits.len(), 1..=2)
    };
    if !is_sized || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hour = digits.parse().ok().filter(|&hour: &i32| hour <= 23)?;
    Some(if repeated { aircheck_conventions::REPEATED_HOUR } else { hour })
}

/// `TimeZoneInfo.ConvertTimeToUtc` d'une heure de station : `None` pour une heure sautee au changement d'heure ; une heure doublee est lue a l'heure
/// d'hiver, donc a sa seconde occurrence.
pub(crate) fn station_time_to_utc(local: NaiveDateTime, zone: TimeZone) -> Option<DateTime> {
    let instant = match zone.from_local_datetime(&local) {
        LocalResult::Single(instant) | LocalResult::Ambiguous(_, instant) => instant,
        LocalResult::None => return None,
    };
    Some(DateTime::new(instant.naive_utc(), DateTimeKind::Utc))
}

/// Espace libre du volume qui porte un dossier (ou son premier ancetre existant : la racine n'existe pas encore au premier lancement) ; -1 si inconnu.
pub fn free_bytes_for(directory: &Path) -> i64 {
    if directory.as_os_str().is_empty() {
        return -1;
    }
    let full = full_path(directory);
    full.ancestors().find(|dir| dir.is_dir()).and_then(available_bytes).unwrap_or(-1)
}

#[cfg(unix)]
fn available_bytes(directory: &Path) -> Option<i64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(directory.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` est une chaine C valide et `info` une zone de sortie de la bonne taille, remplie seulement si l'appel rend 0.
    unsafe {
        let mut info: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut info) == 0).then(|| (info.f_bavail as i64).saturating_mul(info.f_frsize as i64))
    }
}

#[cfg(not(unix))]
fn available_bytes(_directory: &Path) -> Option<i64> {
    None
}
