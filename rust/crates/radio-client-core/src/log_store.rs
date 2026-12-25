//! Log généré (programmation musicale) vu par un client. Porte de `ILogStore.cs`.

use async_trait::async_trait;
use chrono::NaiveDate;
use radio_contracts::{
    AdCampaignDto, AdCampaignReportDto, CategoryDto, CategoryRuleDto, ClockDto, CuePointsDto, DateTime, GenerationJobDto,
    GenerationPreviewDto, GenerationReportDto, GenerationRequestDto, GridAssignmentDto, GridExceptionDto, LoadedHourRegenerationDto,
    LoadedHourReloadDto, LogEntriesRemovalDto, LogHourDto, LogListDto, MusicTemplateDto, RotationRulesDto, ScreenMovePreviewDto,
    ScreenMoveTiming, VoiceDuckDto, VoiceOverlayDto, VoiceSlotFillRequest, VoiceTrackDto, VoiceTrackScheduleDto, free_hour_rules,
    loaded_hour_regeneration, loaded_hour_reload, log_bulk_removal, screen_in_hour_rules, sequence_deletion,
};

use crate::error::Result;
use crate::generation_tracking::GenerationProgress;
use crate::media_store::unsupported;
use crate::runtime::Progress;

const NO_LISTS: &str = "listes séparées non prises en charge par ce magasin";
const NO_SLOTS: &str = "emplacements voice track non pris en charge par ce magasin";

/// Lecture par journée, édition d'une heure planifiée, génération à la demande, et la grille jour × heure (rotations, exceptions), les listes séparées (écrans pub) et l'import / export
/// d'une heure. Implémenté par l'API ; bouchon de démonstration dans le client. Le client ne détient aucune donnée de référence : tout vient du serveur. Les méthodes à implémentation par
/// défaut gardent compatibles les magasins qui ne connaissent que la liste principale (`LogListDto::MAIN_ID`).
#[async_trait]
pub trait LogStore: Send + Sync {
    /// Heures de [`from_utc`, `to_utc`[ de la liste principale, avec leurs lignes et conflits ; les heures non générées sont absentes.
    async fn get_hours(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime) -> Result<Vec<LogHourDto>>;
    async fn replace_entry(&self, station_id: i32, entry_id: i64) -> Result<LogHourDto>;
    async fn remove_entry(&self, station_id: i32, entry_id: i64) -> Result<LogHourDto>;
    async fn move_entry(&self, station_id: i32, entry_id: i64, new_position: i32) -> Result<LogHourDto>;
    async fn generate(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime, overwrite: bool) -> Result<GenerationReportDto>;
    async fn regenerate_hour(&self, station_id: i32, hour_start_utc: DateTime) -> Result<GenerationReportDto>;
    /// Insère un élément de la médiathèque dans une heure planifiée à la position donnée (`i32::MAX` = fin).
    async fn insert_entry(&self, station_id: i32, hour_start_utc: DateTime, position: i32, media_item_id: i64) -> Result<LogHourDto>;

    // ------------------------------------------------------------------ listes séparées

    /// Heures d'une liste (0 = principale).
    async fn get_hours_of(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime, log_list_id: i32) -> Result<Vec<LogHourDto>> {
        if log_list_id == LogListDto::MAIN_ID {
            self.get_hours(station_id, from_utc, to_utc).await
        } else {
            Ok(Vec::new())
        }
    }

    async fn regenerate_hour_of(&self, station_id: i32, hour_start_utc: DateTime, log_list_id: i32) -> Result<GenerationReportDto> {
        if log_list_id == LogListDto::MAIN_ID {
            self.regenerate_hour(station_id, hour_start_utc).await
        } else {
            unsupported(NO_LISTS)
        }
    }

    async fn insert_entry_in(
        &self,
        station_id: i32,
        hour_start_utc: DateTime,
        position: i32,
        media_item_id: i64,
        log_list_id: i32,
    ) -> Result<LogHourDto> {
        if log_list_id == LogListDto::MAIN_ID {
            self.insert_entry(station_id, hour_start_utc, position, media_item_id).await
        } else {
            unsupported(NO_LISTS)
        }
    }

    // ------------------------------------------------------------------ régénérer la suite d'une heure chargée (contrat 1.26)

    /// Le serveur sait régénérer la suite d'une heure déjà chargée dans la playlist d'antenne (contrat 1.26) ; faux : le geste reste grisé.
    fn regenerates_loaded_hours(&self) -> bool {
        false
    }

    /// « Régénérer la suite » d'une heure chargée de la liste principale : `confirmed` faux = aperçu (rien n'est écrit, phrases de la confirmation et jeton fournis) ; vrai = la suite est
    /// tirée à nouveau et remplace les lignes à venir de l'heure dans la playlist d'antenne, jusqu'à la première ligne gardée. `preview_token` : le jeton de l'aperçu confirmé (la playlist a
    /// changé depuis : refus). Un refus est rendu dans `refusal`.
    async fn regenerate_loaded_hour(
        &self,
        _station_id: i32,
        _hour_start_utc: DateTime,
        _confirmed: bool,
        _preview_token: Option<&str>,
    ) -> Result<LoadedHourRegenerationDto> {
        unsupported(loaded_hour_regeneration::TOO_OLD)
    }

    // ------------------------------------------------------------------ log d'une heure chargée et « Recharger l'heure » (contrat 1.35)

    /// Le serveur accepte les modifications du log d'une heure déjà chargée (liste principale) et sait la recharger (contrat 1.35) ; faux : le log d'une heure chargée reste en lecture seule,
    /// ni puce ni « Recharger ».
    fn edits_loaded_hours(&self) -> bool {
        false
    }

    /// « Recharger l'heure » : `confirmed` faux = aperçu (rien n'est écrit, phrases de la confirmation et jeton fournis) ; vrai = la playlist d'antenne de l'heure est rapprochée de son log.
    /// Un refus est rendu dans `refusal` ; sans réponse à une confirmation : `Error::GenerationOutcomeUnknown` (peut-être rechargée) ; serveur trop ancien : `Error::NotSupported`.
    async fn reload_loaded_hour(
        &self,
        _station_id: i32,
        _hour_start_utc: DateTime,
        _confirmed: bool,
        _preview_token: Option<&str>,
    ) -> Result<LoadedHourReloadDto> {
        unsupported(loaded_hour_reload::TOO_OLD)
    }

    // ------------------------------------------------------------------ heure libre et retrait d'un écran (contrat 1.29)

    /// Le serveur connaît l'heure libre et le retrait d'un écran d'une heure (contrat 1.29) ; faux : les deux gestes sont masqués.
    fn supports_free_hours(&self) -> bool {
        false
    }

    /// Le serveur marque aussi une heure déjà chargée, tant qu'elle n'a pas commencé (contrat 1.31) ; faux : le geste reste grisé sur une heure chargée, avec sa raison.
    fn supports_loaded_free_hours(&self) -> bool {
        false
    }

    /// Marque (ou démarque) une heure planifiée de la liste principale comme heure libre : elle passera en entier, l'heure suivante reprendra calée sur l'heure à sa fin. Rend l'heure à jour.
    /// Refus du serveur (heure chargée, passée) : `Error::Api`.
    async fn set_hour_free(&self, _station_id: i32, _hour_start_utc: DateTime, _is_free: bool) -> Result<LogHourDto> {
        unsupported(free_hour_rules::TOO_OLD)
    }

    /// « Retirer l'écran de cette heure » : l'heure de l'écran `list_id` est vidée dans sa liste, son événement n'insère plus rien, ses copies quittent l'heure principale. Rend l'heure
    /// principale à jour.
    async fn remove_screen_from_hour(&self, _station_id: i32, _hour_start_utc: DateTime, _list_id: i32) -> Result<LogHourDto> {
        unsupported(free_hour_rules::TOO_OLD)
    }

    // ------------------------------------------------------------------ écrans dans une heure du LOG (contrat 1.34)

    /// Le serveur sait retirer un spot d'un écran et déplacer un écran entier depuis l'heure ; faux : gestes grisés.
    fn supports_screen_edits_in_hour(&self) -> bool {
        false
    }

    /// Retire la ligne `entry_id` (sa copie dans l'heure principale) de l'écran `list_id`, pour cette heure seulement. Rend l'heure principale à jour (copies recréées : nouveaux
    /// identifiants). Sans réponse : `Error::LogEditOutcomeUnknown`.
    async fn remove_screen_line_from_hour(
        &self,
        _station_id: i32,
        _hour_start_utc: DateTime,
        _list_id: i32,
        _entry_id: i64,
    ) -> Result<LogHourDto> {
        unsupported(screen_in_hour_rules::TOO_OLD)
    }

    /// Déplace l'écran `list_id` entier dans son heure : `position` = indice voulu dans les lignes sans celles de l'écran. `expected_version` : version de l'heure lue (refus si elle a
    /// changé) ; `timing` : que faire de l'heure fixe si elle couperait la ligne d'avant (sans choix : refus, erreur de code screen_move_cut). Sans réponse : `Error::LogEditOutcomeUnknown`.
    async fn move_screen_in_hour(
        &self,
        _station_id: i32,
        _hour_start_utc: DateTime,
        _list_id: i32,
        _position: i32,
        _expected_version: Option<i32>,
        _timing: ScreenMoveTiming,
    ) -> Result<LogHourDto> {
        unsupported(screen_in_hour_rules::TOO_OLD)
    }

    /// Aperçu d'un déplacement d'écran, rien n'est écrit : place finale, heure fixe, ligne qui en hériterait, coupure qu'elle ferait.
    async fn preview_screen_move(
        &self,
        _station_id: i32,
        _hour_start_utc: DateTime,
        _list_id: i32,
        _position: i32,
    ) -> Result<ScreenMovePreviewDto> {
        unsupported(screen_in_hour_rules::TOO_OLD)
    }

    // ------------------------------------------------------------------ retrait groupé (contrat 1.32)

    /// Le serveur sait retirer plusieurs lignes d'un coup (contrat 1.32) ; faux : le geste est grisé.
    fn supports_bulk_removal(&self) -> bool {
        false
    }

    /// Retire d'un coup les lignes `entry_ids` : chaque ligne protégée reste avec sa raison, les autres partent ; rend les heures à jour. Sans réponse du serveur :
    /// `Error::LogRemovalUnknown` (peut-être retirées), jamais un refus.
    async fn remove_entries(&self, _station_id: i32, _entry_ids: &[i64]) -> Result<LogEntriesRemovalDto> {
        unsupported(log_bulk_removal::TOO_OLD)
    }

    async fn get_lists(&self, station_id: i32) -> Result<Vec<LogListDto>> {
        Ok(vec![LogListDto::main(station_id)])
    }
    async fn save_list(&self, _list: &LogListDto) -> Result<LogListDto> {
        unsupported(NO_LISTS)
    }
    async fn delete_list(&self, _station_id: i32, _list_id: i32) -> Result<bool> {
        unsupported(NO_LISTS)
    }

    // ------------------------------------------------------------------ génération avec options et aperçu

    async fn generate_with(&self, station_id: i32, request: &GenerationRequestDto) -> Result<GenerationReportDto> {
        self.generate(station_id, request.from_utc, request.to_utc, request.overwrite).await
    }

    async fn preview_generation(
        &self,
        station_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
        log_list_id: i32,
    ) -> Result<GenerationPreviewDto> {
        Ok(GenerationPreviewDto {
            station_id,
            log_list_id,
            from_utc,
            to_utc,
            ..GenerationPreviewDto::default()
        })
    }

    // ------------------------------------------------------------------ génération suivie (contrat 1.27)

    /// Le serveur fait les générations en tâche de fond et en rend l'avancement (contrat 1.27) : le poste suit une génération heure par heure, la retrouve après une coupure et suit celle
    /// d'un autre. Faux : la génération se fait dans une seule requête, sans avancement.
    fn tracks_generations(&self) -> bool {
        false
    }

    /// Génère et rend le rapport final, en rapportant l'avancement quand le serveur le donne. Ne dit jamais « refusée » à tort : `Error::GenerationInProgress` (une génération tourne déjà,
    /// rien n'est lancé), `Error::GenerationInterrupted` (arrêtée en route sur le serveur, avec ce qui est écrit), `Error::GenerationOutcomeUnknown` (le poste ne sait pas : le serveur l'a
    /// peut-être faite) ; `Error::Api` est un refus écrit par le serveur avant tout tirage.
    async fn run_generation(
        &self,
        station_id: i32,
        request: &GenerationRequestDto,
        _progress: Option<&Progress<GenerationProgress>>,
    ) -> Result<GenerationReportDto> {
        self.generate_with(station_id, request).await
    }

    /// La génération suivie en cours pour la station, sinon la dernière terminée (depuis moins d'une heure) ; `None` s'il n'y en a pas ou si le serveur ne les suit pas.
    async fn current_generation(&self, _station_id: i32) -> Result<Option<GenerationJobDto>> {
        Ok(None)
    }

    /// Suit une génération déjà lancée (par ce poste avant une coupure, ou par un autre) jusqu'à sa fin ; rend son dernier état (mêmes erreurs que [`run_generation`](Self::run_generation)).
    async fn follow_generation(
        &self,
        _station_id: i32,
        job: GenerationJobDto,
        _progress: Option<&Progress<GenerationProgress>>,
    ) -> Result<GenerationJobDto> {
        Ok(job)
    }

    // ------------------------------------------------------------------ grille jour × heure

    async fn get_clocks(&self, _station_id: i32) -> Result<Vec<ClockDto>> {
        Ok(Vec::new())
    }
    /// Crée (`id` 0) ou remplace une horloge et ses créneaux ; retourne la version enregistrée (onglet HORLOGES).
    async fn save_clock(&self, _clock: &ClockDto) -> Result<ClockDto> {
        unsupported("horloges non modifiables avec ce magasin")
    }
    /// Le serveur connaît les créneaux d'horloge « Condition » (contrat 1.30) ; faux : la nature est grisée et aucune horloge qui en contient n'est envoyée (un serveur plus ancien perdrait
    /// les cas sans le dire).
    fn supports_condition_slots(&self) -> bool {
        false
    }
    async fn delete_clock(&self, _station_id: i32, _clock_id: i32) -> Result<bool> {
        unsupported("horloges non modifiables avec ce magasin")
    }
    /// Cases de la grille d'une liste, toutes rotations confondues.
    async fn get_grid(&self, _station_id: i32, _log_list_id: i32) -> Result<Vec<GridAssignmentDto>> {
        Ok(Vec::new())
    }
    /// Écrit des cases (`clock_id` 0 = effacer).
    async fn set_grid(&self, _station_id: i32, _cells: &[GridAssignmentDto]) -> Result<()> {
        unsupported("grille non modifiable avec ce magasin")
    }
    async fn copy_day(&self, _station_id: i32, _from_day: i32, _to_day: i32, _log_list_id: i32) -> Result<()> {
        unsupported("grille non modifiable avec ce magasin")
    }
    async fn get_exceptions(&self, _station_id: i32, _log_list_id: i32) -> Result<Vec<GridExceptionDto>> {
        Ok(Vec::new())
    }
    async fn add_exception(&self, _station_id: i32, _exception: &GridExceptionDto) -> Result<GridExceptionDto> {
        unsupported("grille non modifiable avec ce magasin")
    }
    async fn remove_exception(&self, _station_id: i32, _exception_id: i32) -> Result<bool> {
        unsupported("grille non modifiable avec ce magasin")
    }

    // ------------------------------------------------------------------ séquences musicales

    /// Séquences musicales de la station : par bloc, la suite ordonnée des catégories à boucler.
    async fn get_templates(&self, _station_id: i32) -> Result<Vec<MusicTemplateDto>> {
        Ok(Vec::new())
    }
    /// Crée (`id` 0) ou remplace une séquence ; retourne la version enregistrée.
    async fn save_template(&self, _template: &MusicTemplateDto) -> Result<MusicTemplateDto> {
        unsupported("séquences non modifiables avec ce magasin")
    }
    /// Catégories de la station (sources des créneaux de séquence).
    async fn get_categories(&self, _station_id: i32) -> Result<Vec<CategoryDto>> {
        Ok(Vec::new())
    }

    /// Le serveur sait supprimer une séquence et dit ce qui retient chacune (contrat 1.28 : `delete_blockers`) ; faux : le geste reste grisé et la suppression n'est jamais demandée.
    fn deletes_templates(&self) -> bool {
        false
    }

    /// Supprime une séquence qui ne sert plus (ni créneau d'horloge, ni case de grille, ni exception de date) ; rend la séquence supprimée. Les heures déjà générées ne changent pas. Ne dit
    /// jamais « refusée » à tort : `Error::Api` est une réponse écrite par le serveur (409 : elle sert encore, la raison est son détail ; 404 : il ne la connaît plus) ;
    /// `Error::SequenceDeleteUnknown` : pas de réponse, elle est peut-être supprimée, relire la liste avant de conclure ; `Error::NotSupported` : serveur trop ancien (rien n'est demandé) ou
    /// qui ne connaît pas la route.
    async fn delete_template(&self, _station_id: i32, _template_id: i32) -> Result<MusicTemplateDto> {
        unsupported(sequence_deletion::TOO_OLD)
    }

    // ------------------------------------------------------------------ campagnes publicitaires

    async fn get_campaigns(&self, _station_id: i32, _include_ended: bool) -> Result<Vec<AdCampaignDto>> {
        Ok(Vec::new())
    }
    async fn save_campaign(&self, _campaign: &AdCampaignDto) -> Result<AdCampaignDto> {
        unsupported("campagnes non modifiables avec ce magasin")
    }
    async fn delete_campaign(&self, _station_id: i32, _campaign_id: i32) -> Result<bool> {
        unsupported("campagnes non modifiables avec ce magasin")
    }
    /// Preuve de passage : réservations et passages réels (as-run) du spot sur la période.
    async fn campaign_report(
        &self,
        _station_id: i32,
        _campaign_id: i32,
        _from_utc: DateTime,
        _to_utc: DateTime,
    ) -> Result<AdCampaignReportDto> {
        unsupported("rapport non pris en charge par ce magasin")
    }

    // ------------------------------------------------------------------ règles de rotation et pénalités

    async fn get_rules(&self, _station_id: i32) -> Result<RotationRulesDto> {
        Ok(RotationRulesDto {
            artist_separation_min: 60,
            title_separation_min: 180,
            album_separation_min: 30,
            no_consecutive_slow: true,
            slow_energy_max: 3,
            random_window_percent: 15,
            hour_tolerance_sec: 30,
            ..RotationRulesDto::default()
        })
    }
    async fn save_rules(&self, _station_id: i32, _rules: &RotationRulesDto) -> Result<()> {
        unsupported("règles non modifiables avec ce magasin")
    }
    async fn get_category_rules(&self, _station_id: i32) -> Result<Vec<CategoryRuleDto>> {
        Ok(Vec::new())
    }
    /// Toutes valeurs nulles = la surcharge est retirée.
    async fn save_category_rule(&self, _rule: &CategoryRuleDto) -> Result<()> {
        unsupported("règles non modifiables avec ce magasin")
    }

    // ------------------------------------------------------------------ import / export d'une heure

    /// Contenu du fichier (« xml » Radio réimportable, ou « m3u »).
    async fn export_hour(&self, _station_id: i32, _hour_start_utc: DateTime, _format: &str, _log_list_id: i32) -> Result<String> {
        unsupported("export non pris en charge par ce magasin")
    }
    async fn import_hour(&self, _station_id: i32, _hour_start_utc: DateTime, _content: &str, _log_list_id: i32) -> Result<LogHourDto> {
        unsupported("import non pris en charge par ce magasin")
    }

    // ------------------------------------------------------------------ voice track libre

    /// Pose, déplace ou retire (`None`) la voix posée pendant une ligne d'une heure planifiée ; la voix est un voice track déjà déposé.
    async fn set_overlay(&self, _station_id: i32, _entry_id: i64, _overlay: Option<&VoiceOverlayDto>) -> Result<LogHourDto> {
        unsupported("voix posée non prise en charge par ce magasin")
    }

    /// Insère une ligne voice track déjà déposée juste avant (`before`) ou juste après une ligne d'une heure planifiée. Sert aux magasins sans serveur : avec l'API, le serveur insère au
    /// dépôt du fichier ([`VoiceTrackStore::commit_to_log`](crate::voice_track_store::VoiceTrackStore::commit_to_log)).
    async fn insert_voice_track(
        &self,
        _station_id: i32,
        _anchor_entry_id: i64,
        _before: bool,
        _track: &VoiceTrackDto,
        _previous_cues: Option<&CuePointsDto>,
        _duck: Option<&VoiceDuckDto>,
    ) -> Result<LogHourDto> {
        unsupported("voice track dans une heure planifiée non pris en charge par ce magasin")
    }

    // ------------------------------------------------------------------ voix préparées à l'avance (contrat 1.13)

    /// Voix à préparer des jours locaux `from` à `from` + `days` - 1 (14 jours au plus).
    async fn get_voice_track_schedule(&self, _station_id: i32, _from: NaiveDate, _days: i32) -> Result<VoiceTrackScheduleDto> {
        unsupported("voix à préparer non prises en charge par ce magasin")
    }

    /// Remplit un emplacement voice track avec un voice track déjà déposé (prise refaite, ou déposée seule puis posée).
    async fn fill_voice_slot(&self, _station_id: i32, _slot_entry_id: i64, _request: &VoiceSlotFillRequest) -> Result<LogHourDto> {
        unsupported(NO_SLOTS)
    }

    /// Vide un emplacement voice track : il redevient « à enregistrer ».
    async fn clear_voice_slot(&self, _station_id: i32, _slot_entry_id: i64) -> Result<LogHourDto> {
        unsupported(NO_SLOTS)
    }
}
