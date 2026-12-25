//! Porté de `Airchecks.cs`.

use chrono::NaiveDate;

use crate::record;
use crate::time::DateTime;

record! {
    /// Une pige : l'enregistrement d'une heure d'antenne par le logger du serveur (un fichier par heure locale de la station).
    /// SizeBytes = taille actuelle du fichier ; StartedUtc = debut reel de l'enregistrement (heure ronde, ou plus tard apres un
    /// redemarrage du serveur) ; IsComplete = le fichier n'est plus ecrit et sa taille est plausible pour une heure entiere ;
    /// IsRecording = c'est l'heure en cours (le fichier grossit encore, il n'est pas telechargeable).
    pub struct AircheckHourDto {
        pub hour: i32,
        pub size_bytes: i64,
        pub started_utc: Option<DateTime>,
        pub is_complete: bool,
        pub is_recording: bool,
        pub file_name: String,
    }
}

record! {
    /// Une journee de piges (date locale de la station) : seules les heures dont le fichier existe sont listees.
    pub struct AircheckDayDto {
        pub local_date: NaiveDate,
        pub hours: Vec<AircheckHourDto>,
    }
    computed { total_bytes: i64 }
}

impl AircheckDayDto {
    pub fn total_bytes(&self) -> i64 {
        self.hours.iter().map(|h| h.size_bytes).sum()
    }
}

record! {
    /// Reglages et occupation du logger d'antenne : retention en jours, dossier des piges de la station, espace utilise / libre, fichiers gardes,
    /// qualite d'enregistrement en kb/s (debit MP3 des prochains fichiers ; ajout compatible : un serveur qui ne l'envoie pas enregistre a 128 kb/s).
    pub struct AircheckSettingsDto {
        pub retention_days: i32,
        pub root_directory: String,
        pub used_bytes: i64,
        pub free_bytes: i64,
        pub files_kept: i32,
        pub bitrate_kbps: i32 = aircheck_conventions::DEFAULT_BITRATE_KBPS,
    }
}

record! {
    /// Modification des reglages : retention (1 a 365 jours) et, facultativement, qualite (un des `aircheck_conventions::BITRATE_CHOICES` ;
    /// null = inchangee, ce qu'envoie un client anterieur). Persistees cote serveur, appliquees a la prochaine rotation (heure ronde) : la purge lit la
    /// nouvelle retention, le fichier suivant prend le nouveau debit, celui en cours garde le sien.
    pub struct AircheckSettingsUpdateDto {
        pub retention_days: i32,
        pub bitrate_kbps: Option<i32>,
    }
}

/// Conventions des piges, partagees par le serveur (Content-Disposition, bornes, choix) et le client (fichiers telecharges, validation des champs).
pub mod aircheck_conventions {
    use chrono::NaiveDate;

    pub const MIN_RETENTION_DAYS: i32 = 1;
    pub const MAX_RETENTION_DAYS: i32 = 365;
    /// 128 kb/s : 64 kb/s (ancien defaut) a ete juge mediocre a l'ecoute par la direction (2026-09-24).
    pub const DEFAULT_BITRATE_KBPS: i32 = 128;
    /// Debits MP3 proposes pour les piges, en kb/s : de la voix seule (64) au maximum du format (320) ; ~0,45 Mo par heure et par kb/s.
    pub const BITRATE_CHOICES: &[i32] = &[64, 96, 128, 160, 192, 256, 320];

    /// « RADIO_2026-09-23_21h.mp3 » : station, date locale, heure, extension du codec.
    pub fn file_name(station_code: &str, date: NaiveDate, hour: i32, extension: &str) -> String {
        let dot = if extension.starts_with('.') { "" } else { "." };
        format!("{station_code}_{}_{hour:02}h{dot}{extension}", date.format("%Y-%m-%d"))
    }

    /// Numero, a la suite des 24 autres, de l'heure repetee au passage a l'heure d'hiver : son second passage, qui a son propre fichier. Un ancien poste
    /// ignore cette heure. Le nom du fichier dit quelle heure se repete (« RADIO_2026-10-25_02h-bis.mp3 »).
    pub const REPEATED_HOUR: i32 = 24;

    /// Nom propose pour l'heure repetee ; `hour` : l'heure de l'horloge.
    pub fn repeated_file_name(station_code: &str, date: NaiveDate, hour: i32, extension: &str) -> String {
        let dot = if extension.starts_with('.') { "" } else { "." };
        format!("{station_code}_{}_{hour:02}h-bis{dot}{extension}", date.format("%Y-%m-%d"))
    }

    /// Heure de l'horloge d'un nom fait par [`repeated_file_name`].
    pub fn repeated_hour_of(file_name: &str) -> Option<i32> {
        let hour = file_name[..file_name.find("h-bis.")?].rsplit('_').next()?;
        hour.parse().ok().filter(|hour| (0..=23).contains(hour))
    }

    /// Extension des piges MP3, celle de [`file_name`] par défaut.
    pub const DEFAULT_EXTENSION: &str = ".mp3";

    pub fn is_valid_retention(days: i32) -> bool {
        (MIN_RETENTION_DAYS..=MAX_RETENTION_DAYS).contains(&days)
    }

    /// Seuls les debits de la liste sont acceptes (pas de valeur libre : FFmpeg arrondirait en silence a un palier MPEG).
    pub fn is_valid_bitrate(kbps: i32) -> bool {
        BITRATE_CHOICES.contains(&kbps)
    }
}
