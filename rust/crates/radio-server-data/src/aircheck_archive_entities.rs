//! Piges sur S3.

use chrono::NaiveDate;
use radio_contracts::DateTime;

entity! {
    /// Une pige connue du stockage S3 (ADR-0057) : une ligne par station, journee locale et heure. Le bucket fait foi pour ce qui existe, cette
    /// table garde ce que le bucket ne dit pas : que la copie a ete verifiee, sur quel fichier local, et ce qu'on a deja efface localement.
    /// `verified_at_utc` null : objet vu dans le bucket mais jamais compare au fichier local, ce qui n'autorise aucune suppression.
    /// `missing_since_utc` non nul : absent du dernier inventaire du bucket (bucket change, objet efface a la main) ; la ligne reste, l'heure n'est
    /// plus listee.
    pub struct AircheckArchiveRow, table = "AircheckArchive", auto = (id)
    {
        pub id: i64,
        pub station_code: String,
        pub local_date: NaiveDate = DateTime::MIN.date(),
        pub hour: i32,
        /// Taille exacte de l'objet : liste, seuil de plausibilite et reutilisation du cache du poste en dependent.
        pub size_bytes: i64,
        /// ETag rendu par le service : relu avant d'effacer le fichier local.
        pub e_tag: Option<String>,
        /// SHA-256 du fichier local envoye, en hexadecimal ; null tant qu'il n'a pas ete compare.
        pub sha256: Option<String>,
        /// Date du fichier local au moment de la verification : un fichier qui a change depuis est a renvoyer. Sert aussi de Last-Modified une fois
        /// le fichier efface.
        pub source_last_write_utc: Option<DateTime>,
        pub verified_at_utc: Option<DateTime>,
        pub local_deleted_at_utc: Option<DateTime>,
        pub missing_since_utc: Option<DateTime>,
        pub updated_at_utc: DateTime = DateTime::utc_now(),
    }
}
