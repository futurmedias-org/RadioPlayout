//! Porté de `VoiceTracking.cs`.

use chrono::NaiveDate;

use crate::media::{CuePointsDto, ItemKind};
use crate::scheduling::LogHourDto;
use crate::time::DateTime;
use crate::{record, wire_enum};

/// Conventions de rangement des voice tracks en mediatheque : un VT est un MediaItem ordinaire de Kind Voicetrack.
pub mod voice_track_conventions {

    /// Artiste attribue a tous les voice tracks.
    pub const ARTIST: &str = "Voice track";
    /// Prefixe du champ Comment : « VT par Julie ».
    pub const COMMENT_PREFIX: &str = "VT par ";
    /// Code de la categorie facultative qui accueille les voice tracks, si la station l'a creee.
    pub const CATEGORY_CODE: &str = "VT";
    /// Extension imposee des fichiers enregistres.
    pub const FILE_EXTENSION: &str = ".wav";

    /// Champ Comment d'une prise : « VT par Julie ».
    pub fn comment(recorded_by: &str) -> String {
        format!("{COMMENT_PREFIX}{}", recorded_by.trim())
    }

    /// Nom de l'auteur a partir du champ Comment, chaine vide si le format n'est pas reconnu.
    pub fn recorded_by_from_comment(comment: Option<&str>) -> &str {
        comment.and_then(|c| c.strip_prefix(COMMENT_PREFIX)).unwrap_or("").trim()
    }
}

record! {
    /// Demande d'enregistrement d'un voice track en mediatheque, envoyee par le client avec le contenu WAV.
    /// PreviousCues : marqueurs revises de l'element precedent (segue avance a l'instant ou la voix a commence, fondu),
    /// tels que produits par la session de voice tracking. LogEntryIdBefore / PlaylistEntryIdBefore : ligne apres
    /// laquelle inserer le VT, dans le log genere ou dans la playlist (l'un ou l'autre, ou aucun).
    /// Contrat 1.6 (complement ADR-0014 du 2026-10-01, voice track libre ; ajouts compatibles) : LogEntryIdAfter / PlaylistEntryIdAfter,
    /// ligne AVANT laquelle inserer le VT (voix « avant B », meme quand B ouvre son heure) ; Duck, baisse de ce qui joue sous la voix.
    /// La voix « pendant » un element ne passe pas par ici : le WAV est enregistre seul, puis pose par PUT .../log/entries/{id}/overlay.
    /// Contrat 1.13 (complement ADR-0014 du 2026-11-02) : LogEntryIdSlot, emplacement voice track (ligne de log VoiceSlotMs) que la prise remplit, a
    /// la meme position ; PreviousCues revise alors la ligne jouable qui precede l'emplacement dans son heure, Duck regle la baisse. Exclusif des
    /// autres placements.
    pub struct RegisterVoiceTrackRequest {
        pub station_id: i32,
        /// Nom de fichier propose par le client (sans chemin) ; le serveur le securise et le date.
        pub file_name: String,
        pub duration_ms: i32,
        /// Marqueurs du VT : cue-in / cue-out (rognage des silences), segue (instant ou le suivant demarre), fondu.
        pub cues: CuePointsDto,
        pub previous_media_item_id: Option<i64>,
        pub previous_cues: Option<CuePointsDto>,
        pub log_entry_id_before: Option<i64>,
        pub playlist_entry_id_before: Option<i64>,
        pub recorded_by: String,
        pub recorded_at_utc: DateTime,
        pub title: String,
        pub log_entry_id_after: Option<i64>,
        pub playlist_entry_id_after: Option<i64>,
        pub duck: Option<VoiceDuckDto>,
        pub log_entry_id_slot: Option<i64>,
    }
}

record! {
    /// Baisse de ce qui joue sous un voice track pose AVANT ou APRES un element (complement ADR-0014 du 2026-10-01) : la fin du precedent
    /// descend de DuckDb en DownMs juste avant la voix, y reste, puis s'eteint en UpMs quand le suivant part (ou a la fin de la voix) ;
    /// le debut du suivant lance sous la voix part a DuckDb et remonte en UpMs a la fin de la voix. 0 dB = pas de baisse (comportement
    /// d'avant : la fin du precedent fond a son segue). Portee par la ligne du VT, jamais par ses voisins.
    pub struct VoiceDuckDto {
        pub duck_db: f64 = voice_overlay_rules::DEFAULT_DUCK_DB,
        pub down_ms: i32 = voice_overlay_rules::DEFAULT_DOWN_MS,
        pub up_ms: i32 = voice_overlay_rules::DEFAULT_UP_MS,
    }
    computed { is_active: bool }
}

impl VoiceDuckDto {
    /// Il y a une baisse à faire.
    pub fn is_active(&self) -> bool {
        self.duck_db < -0.05
    }
}

record! {
    /// Voix posee PENDANT un element (complement ADR-0014 du 2026-10-01) : rattachee a sa ligne hote (log ou playlist), elle ne prend
    /// aucun temps d'antenne. Elle demarre OffsetMs apres le cue-in de l'hote, a l'echantillon pres ; l'hote descend de DuckDb en DuckDownMs
    /// juste avant elle, reste baisse pendant la voix (CueInMs..CueOutMs du fichier) et remonte en DuckUpMs ensuite. GainDb : gain propre
    /// de la voix. FilePath / Title / DurationMs sont une copie figee du voice track (MediaItemId) comme pour toute ligne de log.
    pub struct VoiceOverlayDto {
        pub media_item_id: Option<i64>,
        pub file_path: String,
        pub title: String,
        pub duration_ms: i32,
        pub cue_in_ms: i32,
        pub cue_out_ms: i32,
        pub offset_ms: i32,
        pub duck_db: f64 = voice_overlay_rules::DEFAULT_DUCK_DB,
        pub duck_down_ms: i32 = voice_overlay_rules::DEFAULT_DOWN_MS,
        pub duck_up_ms: i32 = voice_overlay_rules::DEFAULT_UP_MS,
        pub gain_db: f64,
    }
    computed { voice_ms: i32 }
}

impl VoiceOverlayDto {
    /// Duree audible de la voix (cue-in a cue-out).
    pub fn voice_ms(&self) -> i32 {
        self.cue_out_ms.wrapping_sub(self.cue_in_ms).max(0)
    }
}

/// Bornes et valeurs par defaut du son d'une voix posee (pendant, avant ou apres), partagees poste / serveur / moteur.
pub mod voice_overlay_rules {
    use crate::media::ItemKind;
    use crate::voice_tracking::{VoiceDuckDto, VoiceOverlayDto};

    pub const DEFAULT_DUCK_DB: f64 = -12.0;
    pub const MIN_DUCK_DB: f64 = -30.0;
    pub const MAX_DUCK_DB: f64 = 0.0;
    pub const DEFAULT_DOWN_MS: i32 = 400;
    pub const DEFAULT_UP_MS: i32 = 800;
    pub const MAX_FADE_MS: i32 = 5000;
    pub const MIN_GAIN_DB: f64 = -12.0;
    pub const MAX_GAIN_DB: f64 = 12.0;

    /// Valeurs ramenees dans leurs bornes (profondeur, temps de descente / remontee, gain, cue-in / cue-out, decalage).
    pub fn normalize(o: &VoiceOverlayDto) -> VoiceOverlayDto {
        let duration_ms = o.duration_ms.max(0);
        let cue_in_ms = o.cue_in_ms.clamp(0, duration_ms);
        VoiceOverlayDto {
            duration_ms,
            cue_in_ms,
            cue_out_ms: if o.cue_out_ms <= 0 { duration_ms } else { o.cue_out_ms }.clamp(cue_in_ms, duration_ms),
            offset_ms: o.offset_ms.max(0),
            duck_db: clamp_duck(o.duck_db),
            duck_down_ms: clamp_fade(o.duck_down_ms),
            duck_up_ms: clamp_fade(o.duck_up_ms),
            gain_db: clamp_gain(o.gain_db),
            ..o.clone()
        }
    }

    /// [`normalize`] pour la baisse sous une voix posée avant ou après.
    pub fn normalize_duck(d: &VoiceDuckDto) -> VoiceDuckDto {
        VoiceDuckDto {
            duck_db: clamp_duck(d.duck_db),
            down_ms: clamp_fade(d.down_ms),
            up_ms: clamp_fade(d.up_ms),
        }
    }

    pub fn clamp_duck(db: f64) -> f64 {
        if db.is_finite() {
            db.clamp(MIN_DUCK_DB, MAX_DUCK_DB)
        } else {
            DEFAULT_DUCK_DB
        }
    }

    pub fn clamp_fade(ms: i32) -> i32 {
        ms.clamp(0, MAX_FADE_MS)
    }

    pub fn clamp_gain(db: f64) -> f64 {
        if db.is_finite() { db.clamp(MIN_GAIN_DB, MAX_GAIN_DB) } else { 0.0 }
    }

    /// Ce qui empeche de poser la voix sur un hote de duree d'antenne `host_air_ms` (cue-in au depart du suivant) : fichier,
    /// duree, voix vide, decalage hors de l'hote, reglages hors bornes. Liste vide = acceptable. Phrases d'operateur, en francais.
    pub fn validate(o: Option<&VoiceOverlayDto>, host_air_ms: i32) -> Vec<String> {
        let Some(o) = o else {
            return vec!["Aucune voix à poser.".to_owned()];
        };
        let mut errors = Vec::new();
        if o.file_path.trim().is_empty() && o.media_item_id.is_none() {
            errors.push("La voix n'a pas de fichier.".to_owned());
        }
        if o.duration_ms <= 0 {
            errors.push("La durée de la voix doit être positive.".to_owned());
        }
        if o.cue_in_ms < 0 || o.cue_out_ms > o.duration_ms || o.cue_out_ms <= o.cue_in_ms {
            errors.push("Le début et la fin de la voix sont incohérents.".to_owned());
        }
        if o.offset_ms < 0 {
            errors.push("La voix ne peut pas commencer avant l'élément.".to_owned());
        } else if host_air_ms > 0 && o.offset_ms > host_air_ms {
            errors.push("La voix commence après la fin de l'élément.".to_owned());
        }
        if !(MIN_DUCK_DB..=MAX_DUCK_DB).contains(&o.duck_db) {
            errors.push(format!(
                "La baisse de l'élément doit être entre {MIN_DUCK_DB:.0} et {MAX_DUCK_DB:.0} dB."
            ));
        }
        if [o.duck_down_ms, o.duck_up_ms].iter().any(|ms| !(0..=MAX_FADE_MS).contains(ms)) {
            errors.push(format!(
                "Les temps de descente et de remontée doivent être entre 0 et {} s.",
                MAX_FADE_MS / 1000
            ));
        }
        if !(MIN_GAIN_DB..=MAX_GAIN_DB).contains(&o.gain_db) {
            errors.push(format!(
                "Le gain de la voix doit être entre {MIN_GAIN_DB:.0} et +{MAX_GAIN_DB:.0} dB."
            ));
        }
        errors
    }

    /// Elements qui ne peuvent pas porter de voix : commandes (jamais a l'antenne), voice tracks eux-memes.
    pub fn can_host(kind: ItemKind, file_path: Option<&str>) -> bool {
        !matches!(kind, ItemKind::Command | ItemKind::Voicetrack) && !file_path.is_some_and(|p| p.starts_with("command:"))
    }
}

record! {
    /// Un voice track enregistre en mediatheque.
    pub struct VoiceTrackDto {
        pub media_item_id: i64,
        pub file_path: String,
        pub duration_ms: i32,
        pub cues: CuePointsDto,
        pub recorded_at_utc: DateTime,
        pub recorded_by: String,
        pub title: String,
    }
}

record! {
    /// Resultat d'un enregistrement suivi d'une insertion dans le log : l'heure est null si aucune ligne de log n'etait visee.
    pub struct VoiceTrackPlacementDto {
        pub track: VoiceTrackDto,
        pub hour: Option<LogHourDto>,
    }
}

// ------------------------------------------------------------------ voix preparees a l'avance (contrat 1.13, complement ADR-0014 du 2026-11-02)

/// Bornes et textes des emplacements voice track (creneau d'horloge `ClockSlotKind::VoiceTrack`), partages poste / serveur.
pub mod voice_slot_rules {

    /// Duree nominale par defaut d'un emplacement : 20 s.
    pub const DEFAULT_NOMINAL_MS: i32 = 20_000;
    pub const MIN_NOMINAL_MS: i32 = 1_000;
    pub const MAX_NOMINAL_MS: i32 = 600_000;
    /// Titre d'une ligne d'emplacement encore vide, sans libelle.
    pub const PENDING_TITLE: &str = "Voice track à enregistrer";
    /// Note d'une ligne d'emplacement vide.
    pub const PENDING_NOTE: &str = "à enregistrer";
    /// Periode maximale d'une lecture des voix a preparer (jours).
    pub const MAX_DAYS: i32 = 14;

    /// Duree nominale effective : celle du creneau, ramenee dans ses bornes, 20 s si absente.
    pub fn nominal(ms: Option<i32>) -> i32 {
        ms.filter(|v| *v > 0)
            .map_or(DEFAULT_NOMINAL_MS, |v| v.clamp(MIN_NOMINAL_MS, MAX_NOMINAL_MS))
    }

    /// Titre de la ligne d'un emplacement vide : son libelle, sinon « Voice track à enregistrer ».
    pub fn title(label: Option<&str>) -> &str {
        label.map(str::trim).filter(|l| !l.is_empty()).unwrap_or(PENDING_TITLE)
    }
}

record! {
    /// Remplissage d'un emplacement voice track avec un voice track deja enregistre (PUT S/log/entries/{id}/voicetrack, contrat 1.13) : la voix
    /// prend la place de l'emplacement. PreviousCues : marqueurs revises de la ligne jouable qui precede l'emplacement dans son heure (segue
    /// avance a l'instant ou la voix commence, fondu, comme pour une voix libre) ; Duck : baisse de ce qui joue sous la voix.
    pub struct VoiceSlotFillRequest {
        pub media_item_id: i64,
        pub previous_cues: Option<CuePointsDto>,
        pub duck: Option<VoiceDuckDto>,
    }
}

wire_enum! {
    /// Nature d'une voix de la liste des voix a preparer.
    pub enum VoiceTrackScheduleKind {
        /// Emplacement prevu par l'horloge (vide ou rempli).
        Slot = 0,
        /// Voix libre posee avant ou apres une ligne (ligne voice track hors emplacement).
        Free = 1,
        /// Voix posee pendant une ligne (Host = la ligne qui la porte).
        Overlay = 2,
    }
}

wire_enum! {
    /// Etat d'une voix : a enregistrer (emplacement vide) ou enregistree.
    pub enum VoiceTrackScheduleState {
        ToRecord = 0,
        Recorded = 1,
    }
}

record! {
    /// Ligne voisine d'une voix (precedent, suivant) ou ligne qui porte une voix posee : ce qu'il faut au poste pour jouer la fin de A et le debut de
    /// B (fichier par GET /api/media/{mediaItemId}/file). Cues : pour le precedent d'un emplacement deja rempli, les marqueurs d'avant sa revision
    /// par la voix (ceux sur lesquels caler une nouvelle prise) ; sinon ceux de la ligne. IntroMs / OutroMs : duree de l'intro (cue-in a fin
    /// d'intro) et de l'outro (debut d'outro a cue-out), null si inconnues. HourStartUtc : heure de log de la ligne (le precedent d'une voix en tete
    /// d'heure est la derniere ligne de l'heure d'avant).
    pub struct VoiceTrackContextDto {
        pub log_entry_id: i64,
        pub media_item_id: Option<i64>,
        pub kind: ItemKind,
        pub title: String,
        pub artist: String,
        pub duration_ms: i32,
        pub cues: CuePointsDto,
        pub air_length_ms: i32,
        pub scheduled_at_utc: DateTime,
        pub hour_start_utc: DateTime,
    }
    computed { intro_ms: Option<i32>, outro_ms: Option<i32> }
}

impl VoiceTrackContextDto {
    /// Durée de l'intro, du cue-in à la fin d'intro.
    pub fn intro_ms(&self) -> Option<i32> {
        self.cues
            .intro_end_ms
            .filter(|i| *i > self.cues.cue_in_ms)
            .map(|i| i.wrapping_sub(self.cues.cue_in_ms))
    }

    /// Durée de l'outro, de son début au cue-out.
    pub fn outro_ms(&self) -> Option<i32> {
        let end = self.cues.cue_out_ms.unwrap_or(self.duration_ms);
        self.cues.outro_start_ms.filter(|o| end > *o).map(|o| end.wrapping_sub(o))
    }
}

record! {
    /// Une voix de la liste : ligne de log (emplacement, voix libre, ou ligne hote d'une voix posee), position dans l'heure (Position = rang de la
    /// ligne, OffsetMs = depart prevu depuis le debut de l'heure), depart prevu, libelle, etat, auteur et date d'enregistrement, duree (nominale si
    /// a enregistrer, du voice track sinon), voice track, contexte. Editable : faux pour une heure deja chargee dans la playlist ou commencee.
    /// Voix posee : Host = la ligne qui la porte, OverlayOffsetMs = depart de la voix depuis le cue-in de l'hote ; Previous / Next entourent l'hote.
    pub struct VoiceTrackScheduleItemDto {
        pub log_entry_id: i64,
        pub kind: VoiceTrackScheduleKind,
        pub state: VoiceTrackScheduleState,
        pub hour_start_utc: DateTime,
        pub position: i32,
        pub offset_ms: i32,
        pub scheduled_at_utc: DateTime,
        pub label: Option<String>,
        pub duration_ms: i32,
        pub nominal_ms: Option<i32>,
        pub media_item_id: Option<i64>,
        pub title: Option<String>,
        pub recorded_by: Option<String>,
        pub recorded_at_utc: Option<DateTime>,
        pub editable: bool,
        pub previous: Option<VoiceTrackContextDto>,
        pub next: Option<VoiceTrackContextDto>,
        pub host: Option<VoiceTrackContextDto>,
        pub overlay_offset_ms: Option<i32>,
    }
}

record! {
    /// Une heure qui porte au moins une voix (heure locale Hour du jour Date) : etat de l'heure de log (0 planifiee, 1 chargee), Editable (planifiee
    /// et pas commencee), raison sinon, totaux (voix a enregistrer et leur duree nominale, voix enregistrees et leur duree), voix dans l'ordre.
    pub struct VoiceTrackScheduleHourDto {
        pub hour_start_utc: DateTime,
        pub date: NaiveDate,
        pub hour: i32,
        pub state: i32,
        pub editable: bool,
        pub read_only_reason: Option<String>,
        pub to_record: i32,
        pub recorded: i32,
        pub to_record_ms: i32,
        pub recorded_ms: i32,
        pub items: Vec<VoiceTrackScheduleItemDto>,
    }
}

record! {
    /// Une journee locale de la periode : heures de log generees, totaux du jour, heures qui portent des voix (les autres sont omises).
    pub struct VoiceTrackScheduleDayDto {
        pub date: NaiveDate,
        pub generated_hours: i32,
        pub to_record: i32,
        pub recorded: i32,
        pub to_record_ms: i32,
        pub recorded_ms: i32,
        pub hours: Vec<VoiceTrackScheduleHourDto>,
    }
}

record! {
    /// Voix a preparer d'une station sur une periode (GET S/log/voicetracks, contrat 1.13) : dates locales From..To incluses (14 jours au plus),
    /// fuseau de la station, totaux, journees dans l'ordre (toutes, meme sans voix).
    pub struct VoiceTrackScheduleDto {
        pub station_id: i32,
        pub station_code: String,
        pub time_zone: String,
        pub from: NaiveDate,
        pub to: NaiveDate,
        pub generated_at_utc: DateTime,
        pub to_record: i32,
        pub recorded: i32,
        pub to_record_ms: i32,
        pub recorded_ms: i32,
        pub days: Vec<VoiceTrackScheduleDayDto>,
    }
}
