//! Log de demonstration en memoire. Porte de `DemoLogStore.cs` et `DemoLogStore.BulkRemoval.cs`.

mod bulk_removal;
mod generation;
mod hours;
mod loaded_hours;
mod reference;
mod screens;
mod seed;
mod voice_slots;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::NaiveDate;
use indexmap::IndexMap;
use radio_client_core::generation_tracking::GenerationProgress;
use radio_client_core::log_store::LogStore;
use radio_client_core::media_store::MediaStore;
use radio_client_core::{Error, Progress, Result};
use radio_contracts::{
    AdCampaignDto, AdCampaignReportDto, CategoryDto, CategoryRuleDto, ClockDto, CuePointsDto, DateTime, GenerationJobDto,
    GenerationPreviewDto, GenerationReportDto, GenerationRequestDto, GridAssignmentDto, GridExceptionDto, LoadedHourRegenerationDto,
    LoadedHourReloadDto, LogEntriesRemovalDto, LogHourDto, LogListDto, MusicTemplateDto, RotationRulesDto, ScreenMovePreviewDto,
    ScreenMoveTiming, TimeZone, VoiceDuckDto, VoiceOverlayDto, VoiceSlotFillRequest, VoiceTrackDto, VoiceTrackScheduleDto,
};

use crate::local_time::machine_zone;
use crate::support::{blocking, lock};

/// Voice track depose par le magasin local (copie et journal), par son identifiant ; appele hors du fil de l'appelant, il peut lire le disque.
pub type VoiceLookup = Arc<dyn Fn(i64) -> Option<VoiceTrackDto> + Send + Sync>;
pub type Clock = Arc<dyn Fn() -> DateTime + Send + Sync>;

/// Ce que la demonstration joue. Par defaut, un serveur a jour ; les tests jouent un serveur plus ancien, une reponse perdue ou une autre heure.
#[derive(Clone)]
pub struct DemoLogOptions {
    /// Fichier lisible des voix deja enregistrees (« Écouter ») ; `None` : pas d'ecoute.
    pub voice_file_path: Option<String>,
    /// Compte qui enregistre les voix de cette session (« par admin »).
    pub current_user: String,
    /// Le remplissage d'un emplacement ne transmet que l'identifiant de la voix. `None` : voix inconnue (duree prevue, sans fichier).
    pub voice_lookup: Option<VoiceLookup>,
    /// Mediatheque ou lire l'element insere ; `None` : un titre du pool.
    pub media: Option<Arc<dyn MediaStore>>,
    /// Supprime une sequence, comme un serveur 1.28 ; faux : pas de raisons de refus, suppression jamais faite.
    pub deletes_sequences: bool,
    /// Temps simule par heure tiree d'une generation suivie.
    pub generation_hour_delay: Duration,
    /// Regenere la suite d'une heure chargee, comme un serveur 1.26.
    pub regenerates_loaded: bool,
    /// Edite le log d'une heure chargee et la recharge, comme un serveur 1.35.
    pub edits_loaded: bool,
    /// Heures libres et retrait d'un ecran, comme un serveur 1.29.
    pub free_hours: bool,
    /// Marque aussi une heure chargee pas encore commencee, comme un serveur 1.31.
    pub loaded_free_hours: bool,
    /// Creneaux Condition, comme un serveur 1.30.
    pub condition_slots: bool,
    /// Ecrans dans une heure du log, comme un serveur 1.34.
    pub screen_edits: bool,
    /// Retrait de plusieurs lignes, comme un serveur 1.32.
    pub bulk_removal: bool,
    /// La reponse du prochain retrait groupe se perd : `Some(true)` apres avoir retire, `Some(false)` avant.
    pub lose_next_bulk_answer: Option<bool>,
    /// Heure du « serveur » pour les lignes passees du retrait groupe ; `None` : celle de la demonstration.
    pub bulk_now: Option<Clock>,
    /// Heure de la demonstration ; `None` : celle de la machine.
    pub now: Option<Clock>,
    /// Fuseau de la demonstration : celui du poste.
    pub time_zone: TimeZone,
}

impl Default for DemoLogOptions {
    fn default() -> Self {
        DemoLogOptions {
            voice_file_path: None,
            current_user: "démo".to_owned(),
            voice_lookup: None,
            media: None,
            deletes_sequences: true,
            generation_hour_delay: Duration::ZERO,
            regenerates_loaded: true,
            edits_loaded: true,
            free_hours: true,
            loaded_free_hours: true,
            condition_slots: true,
            screen_edits: true,
            bulk_removal: true,
            lose_next_bulk_answer: None,
            bulk_now: None,
            now: None,
            time_zone: machine_zone(),
        }
    }
}

impl DemoLogOptions {
    fn now(&self) -> DateTime {
        self.now.as_ref().map_or_else(DateTime::utc_now, |now| now())
    }
}

impl fmt::Debug for DemoLogOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DemoLogOptions")
            .field("current_user", &self.current_user)
            .field("voice_file_path", &self.voice_file_path)
            .field("time_zone", &self.time_zone)
            .finish_non_exhaustive()
    }
}

/// Gestes recus (tests).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DemoLogCalls {
    pub template_deletes: i32,
    /// « Régénérer la suite », apercus compris.
    pub loaded_regenerations: i32,
    /// Jeton recu au dernier appel : la confirmation renvoie celui de l'apercu, un apercu n'en porte pas.
    pub last_preview_token: Option<String>,
    /// « Recharger l'heure », apercus compris.
    pub reloads: i32,
    pub last_reload_token: Option<String>,
    /// Marquer ou demarquer une heure libre, retirer un ecran.
    pub free_hours: i32,
    /// Retirer une ligne d'un ecran, deplacer un ecran.
    pub screen_edits: i32,
    pub bulk_removals: i32,
    /// Lignes demandees au dernier retrait groupe.
    pub last_bulk_removal: Vec<i64>,
}

/// Des heures plausibles avec habillage a heure fixe, reperes souples, quelques regles assouplies et une heure trop courte pour montrer les conflits. Les heures passees sont
/// « chargees ». Memes regles et memes phrases que le serveur.
pub struct DemoLogStore {
    state: Mutex<State>,
}

/// (liste, jour, heure, rotation) → (horloge, sequence)
type Grid = IndexMap<(i32, i32, i32, String), (i32, Option<i32>)>;

struct DemoVoice {
    recorded_by: String,
    recorded_at_utc: DateTime,
}

struct State {
    seed: i32,
    options: DemoLogOptions,
    calls: DemoLogCalls,
    /// Heures de la liste principale, par debut (ticks).
    hours: BTreeMap<i64, LogHourDto>,
    /// Heures des autres listes.
    list_hours: BTreeMap<(i32, i64), LogHourDto>,
    /// Auteur et date de chaque voix, par ligne.
    voices: HashMap<i64, DemoVoice>,
    /// Par emplacement rempli : le precedent revise et ses marqueurs d'avant la prise, rendus au vidage ou a la reprise.
    revisions: HashMap<i64, (i64, CuePointsDto)>,
    next_id: i64,
    lists: Vec<LogListDto>,
    clocks: Vec<ClockDto>,
    next_clock_id: i32,
    next_clock_slot_id: i32,
    grid: Grid,
    exceptions: Vec<GridExceptionDto>,
    next_exception_id: i32,
    categories: Vec<CategoryDto>,
    templates: Vec<MusicTemplateDto>,
    next_template_id: i32,
    next_slot_id: i32,
    rules: RotationRulesDto,
    category_rules: BTreeMap<i32, CategoryRuleDto>,
    campaigns: Vec<AdCampaignDto>,
    next_campaign_id: i32,
    last_job: Option<GenerationJobDto>,
}

fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::InvalidArgument(message.into()))
}

fn conflict<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::InvalidOperation(message.into()))
}

fn unsupported<T>(message: &str) -> Result<T> {
    Err(Error::NotSupported(message.to_owned()))
}

/// Prend un numero.
fn next(id: &mut i32) -> i32 {
    *id += 1;
    *id - 1
}

/// Les heures de [`from`, `to`[, de `from` en `from` + 1 h.
fn slots_of_hours(from: DateTime, to: DateTime) -> impl Iterator<Item = DateTime> {
    std::iter::successors(Some(from), |t| Some(t.add_ms(3_600_000))).take_while(move |t| *t < to)
}

impl State {
    fn now(&self) -> DateTime {
        self.options.now()
    }
}

impl Default for DemoLogStore {
    fn default() -> Self {
        Self::new(7)
    }
}

impl fmt::Debug for DemoLogStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.state);
        f.debug_struct("DemoLogStore")
            .field("seed", &state.seed)
            .field("options", &state.options)
            .field("hours", &state.hours.len())
            .finish_non_exhaustive()
    }
}

impl DemoLogStore {
    pub fn new(seed: i32) -> Self {
        Self::with_options(seed, DemoLogOptions::default())
    }

    pub fn with_options(seed: i32, options: DemoLogOptions) -> Self {
        let today = options.now().in_zone(options.time_zone).date();
        DemoLogStore {
            state: Mutex::new(State {
                seed,
                options,
                calls: DemoLogCalls::default(),
                hours: BTreeMap::new(),
                list_hours: BTreeMap::new(),
                voices: HashMap::new(),
                revisions: HashMap::new(),
                next_id: 1000,
                lists: seed::lists(),
                clocks: seed::clocks(),
                next_clock_id: 6,
                next_clock_slot_id: 100,
                grid: seed::grid(),
                exceptions: seed::exceptions(),
                next_exception_id: 2,
                categories: seed::categories(),
                templates: seed::templates(),
                next_template_id: 4,
                next_slot_id: 100,
                rules: seed::rules(),
                category_rules: seed::category_rules(),
                campaigns: seed::campaigns(today),
                next_campaign_id: 4,
                last_job: None,
            }),
        }
    }

    pub fn options(&self) -> DemoLogOptions {
        lock(&self.state).options.clone()
    }

    /// Change ce que la demonstration joue.
    pub fn configure(&self, change: impl FnOnce(&mut DemoLogOptions)) {
        change(&mut lock(&self.state).options);
    }

    pub fn calls(&self) -> DemoLogCalls {
        lock(&self.state).calls.clone()
    }

    /// L'heure entre dans la playlist d'antenne : elle devient « chargée », comme au chargement de H:45.
    pub fn mark_loaded(&self, hour_start_utc: DateTime) {
        lock(&self.state).mark_loaded(hour_start_utc);
    }
}

#[async_trait]
impl LogStore for DemoLogStore {
    async fn get_hours(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime) -> Result<Vec<LogHourDto>> {
        Ok(lock(&self.state).hours_in(station_id, from_utc, to_utc))
    }

    async fn replace_entry(&self, _station_id: i32, entry_id: i64) -> Result<LogHourDto> {
        lock(&self.state).replace_entry(entry_id)
    }

    async fn remove_entry(&self, _station_id: i32, entry_id: i64) -> Result<LogHourDto> {
        lock(&self.state).remove_entry(entry_id)
    }

    async fn move_entry(&self, _station_id: i32, entry_id: i64, new_position: i32) -> Result<LogHourDto> {
        lock(&self.state).move_entry(entry_id, new_position)
    }

    async fn generate(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime, overwrite: bool) -> Result<GenerationReportDto> {
        Ok(lock(&self.state).generate_main(station_id, from_utc, to_utc, overwrite))
    }

    async fn regenerate_hour(&self, station_id: i32, hour_start_utc: DateTime) -> Result<GenerationReportDto> {
        self.generate(station_id, hour_start_utc, hour_start_utc.add_ms(3_600_000), true)
            .await
    }

    async fn insert_entry(&self, _station_id: i32, hour_start_utc: DateTime, position: i32, media_item_id: i64) -> Result<LogHourDto> {
        let media = {
            let state = lock(&self.state);
            state.hour_to_fill(hour_start_utc)?;
            state.options.media.clone()
        };
        let detail = match media {
            Some(media) => media.detail(media_item_id).await?,
            None => None,
        };
        lock(&self.state).insert_entry(hour_start_utc, position, media_item_id, detail)
    }

    // ------------------------------------------------------------------ listes separees

    async fn get_hours_of(&self, station_id: i32, from_utc: DateTime, to_utc: DateTime, log_list_id: i32) -> Result<Vec<LogHourDto>> {
        let mut state = lock(&self.state);
        if log_list_id == LogListDto::MAIN_ID {
            return Ok(state.hours_in(station_id, from_utc, to_utc));
        }
        let hours = state
            .list_hours
            .iter()
            .filter(|((list, _), h)| *list == log_list_id && (from_utc..to_utc).contains(&h.hour_start_utc));
        Ok(hours.map(|(_, h)| h.clone()).collect())
    }

    async fn regenerate_hour_of(&self, station_id: i32, hour_start_utc: DateTime, log_list_id: i32) -> Result<GenerationReportDto> {
        let request = GenerationRequestDto {
            from_utc: hour_start_utc,
            to_utc: hour_start_utc.add_ms(3_600_000),
            log_list_id,
            ..Default::default()
        };
        self.generate_with(station_id, &request).await
    }

    fn regenerates_loaded_hours(&self) -> bool {
        self.options().regenerates_loaded
    }

    async fn regenerate_loaded_hour(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        confirmed: bool,
        preview_token: Option<&str>,
    ) -> Result<LoadedHourRegenerationDto> {
        lock(&self.state).regenerate_loaded(hour_start_utc, confirmed, preview_token)
    }

    fn edits_loaded_hours(&self) -> bool {
        self.options().edits_loaded
    }

    async fn reload_loaded_hour(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        confirmed: bool,
        preview_token: Option<&str>,
    ) -> Result<LoadedHourReloadDto> {
        lock(&self.state).reload_loaded(hour_start_utc, confirmed, preview_token)
    }

    fn supports_free_hours(&self) -> bool {
        self.options().free_hours
    }

    fn supports_loaded_free_hours(&self) -> bool {
        let options = self.options();
        options.free_hours && options.loaded_free_hours
    }

    async fn set_hour_free(&self, _station_id: i32, hour_start_utc: DateTime, is_free: bool) -> Result<LogHourDto> {
        lock(&self.state).set_hour_free(hour_start_utc, is_free)
    }

    async fn remove_screen_from_hour(&self, _station_id: i32, hour_start_utc: DateTime, list_id: i32) -> Result<LogHourDto> {
        lock(&self.state).remove_screen(hour_start_utc, list_id)
    }

    fn supports_screen_edits_in_hour(&self) -> bool {
        self.options().screen_edits
    }

    async fn remove_screen_line_from_hour(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        entry_id: i64,
    ) -> Result<LogHourDto> {
        lock(&self.state).remove_screen_line(hour_start_utc, list_id, entry_id)
    }

    async fn move_screen_in_hour(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        position: i32,
        expected_version: Option<i32>,
        timing: ScreenMoveTiming,
    ) -> Result<LogHourDto> {
        lock(&self.state).move_screen(hour_start_utc, list_id, position, expected_version, timing)
    }

    async fn preview_screen_move(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        position: i32,
    ) -> Result<ScreenMovePreviewDto> {
        lock(&self.state).preview_screen_move(hour_start_utc, list_id, position)
    }

    fn supports_bulk_removal(&self) -> bool {
        self.options().bulk_removal
    }

    async fn remove_entries(&self, _station_id: i32, entry_ids: &[i64]) -> Result<LogEntriesRemovalDto> {
        let options = self.options();
        let now = options.bulk_now.as_ref().map_or_else(|| options.now(), |clock| clock());
        lock(&self.state).remove_entries(entry_ids, now)
    }

    async fn get_lists(&self, _station_id: i32) -> Result<Vec<LogListDto>> {
        Ok(lock(&self.state).lists.clone())
    }

    async fn save_list(&self, list: &LogListDto) -> Result<LogListDto> {
        Ok(lock(&self.state).save_list(list))
    }

    async fn delete_list(&self, _station_id: i32, list_id: i32) -> Result<bool> {
        let lists = &mut lock(&self.state).lists;
        let before = lists.len();
        lists.retain(|l| l.id != list_id || l.is_main());
        Ok(lists.len() < before)
    }

    // ------------------------------------------------------------------ generation

    async fn generate_with(&self, station_id: i32, request: &GenerationRequestDto) -> Result<GenerationReportDto> {
        lock(&self.state).generate_with(station_id, request)
    }

    async fn preview_generation(
        &self,
        station_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
        log_list_id: i32,
    ) -> Result<GenerationPreviewDto> {
        Ok(lock(&self.state).preview(station_id, from_utc, to_utc, log_list_id))
    }

    /// Comme un serveur 1.27 : la generation se suit heure par heure (ecrans d'abord, puis la principale), la derniere reste lisible une heure.
    fn tracks_generations(&self) -> bool {
        true
    }

    async fn run_generation(
        &self,
        station_id: i32,
        request: &GenerationRequestDto,
        progress: Option<&Progress<GenerationProgress>>,
    ) -> Result<GenerationReportDto> {
        self.run(station_id, request, progress).await
    }

    async fn current_generation(&self, _station_id: i32) -> Result<Option<GenerationJobDto>> {
        Ok(lock(&self.state).current_generation())
    }

    async fn follow_generation(
        &self,
        _station_id: i32,
        job: GenerationJobDto,
        progress: Option<&Progress<GenerationProgress>>,
    ) -> Result<GenerationJobDto> {
        Ok(self.follow(job, progress).await)
    }

    // ------------------------------------------------------------------ referentiel

    async fn get_clocks(&self, _station_id: i32) -> Result<Vec<ClockDto>> {
        Ok(lock(&self.state).clocks.clone())
    }

    async fn save_clock(&self, clock: &ClockDto) -> Result<ClockDto> {
        lock(&self.state).save_clock(clock)
    }

    fn supports_condition_slots(&self) -> bool {
        self.options().condition_slots
    }

    async fn delete_clock(&self, _station_id: i32, clock_id: i32) -> Result<bool> {
        lock(&self.state).delete_clock(clock_id)
    }

    async fn get_grid(&self, _station_id: i32, log_list_id: i32) -> Result<Vec<GridAssignmentDto>> {
        Ok(lock(&self.state).grid_of(log_list_id))
    }

    async fn set_grid(&self, _station_id: i32, cells: &[GridAssignmentDto]) -> Result<()> {
        lock(&self.state).set_grid(cells)
    }

    async fn copy_day(&self, _station_id: i32, from_day: i32, to_day: i32, log_list_id: i32) -> Result<()> {
        lock(&self.state).copy_day(from_day, to_day, log_list_id);
        Ok(())
    }

    async fn get_exceptions(&self, _station_id: i32, log_list_id: i32) -> Result<Vec<GridExceptionDto>> {
        Ok(lock(&self.state)
            .exceptions
            .iter()
            .filter(|x| x.log_list_id == log_list_id)
            .cloned()
            .collect())
    }

    async fn add_exception(&self, _station_id: i32, exception: &GridExceptionDto) -> Result<GridExceptionDto> {
        Ok(lock(&self.state).add_exception(exception))
    }

    async fn remove_exception(&self, _station_id: i32, exception_id: i32) -> Result<bool> {
        let exceptions = &mut lock(&self.state).exceptions;
        let before = exceptions.len();
        exceptions.retain(|x| x.id != exception_id);
        Ok(exceptions.len() < before)
    }

    async fn get_templates(&self, _station_id: i32) -> Result<Vec<MusicTemplateDto>> {
        Ok(lock(&self.state).templates())
    }

    async fn save_template(&self, template: &MusicTemplateDto) -> Result<MusicTemplateDto> {
        lock(&self.state).save_template(template)
    }

    async fn get_categories(&self, _station_id: i32) -> Result<Vec<CategoryDto>> {
        Ok(lock(&self.state).categories.clone())
    }

    fn deletes_templates(&self) -> bool {
        self.options().deletes_sequences
    }

    async fn delete_template(&self, _station_id: i32, template_id: i32) -> Result<MusicTemplateDto> {
        lock(&self.state).delete_template(template_id)
    }

    async fn get_campaigns(&self, _station_id: i32, include_ended: bool) -> Result<Vec<AdCampaignDto>> {
        Ok(lock(&self.state).campaigns(include_ended))
    }

    async fn save_campaign(&self, campaign: &AdCampaignDto) -> Result<AdCampaignDto> {
        lock(&self.state).save_campaign(campaign)
    }

    async fn delete_campaign(&self, _station_id: i32, campaign_id: i32) -> Result<bool> {
        let campaigns = &mut lock(&self.state).campaigns;
        let before = campaigns.len();
        campaigns.retain(|c| c.id != campaign_id);
        Ok(campaigns.len() < before)
    }

    async fn campaign_report(
        &self,
        _station_id: i32,
        campaign_id: i32,
        from_utc: DateTime,
        to_utc: DateTime,
    ) -> Result<AdCampaignReportDto> {
        lock(&self.state).campaign_report(campaign_id, from_utc, to_utc)
    }

    async fn get_rules(&self, _station_id: i32) -> Result<RotationRulesDto> {
        Ok(lock(&self.state).rules.clone())
    }

    async fn save_rules(&self, _station_id: i32, rules: &RotationRulesDto) -> Result<()> {
        lock(&self.state).rules = rules.clone();
        Ok(())
    }

    async fn get_category_rules(&self, _station_id: i32) -> Result<Vec<CategoryRuleDto>> {
        Ok(lock(&self.state).category_rules.values().cloned().collect())
    }

    async fn save_category_rule(&self, rule: &CategoryRuleDto) -> Result<()> {
        let rules = &mut lock(&self.state).category_rules;
        if rule.is_empty() {
            rules.remove(&rule.category_id);
        } else {
            rules.insert(rule.category_id, rule.clone());
        }
        Ok(())
    }

    // ------------------------------------------------------------------ import / export d'une heure

    async fn export_hour(&self, station_id: i32, hour_start_utc: DateTime, format: &str, log_list_id: i32) -> Result<String> {
        lock(&self.state).export_hour(station_id, hour_start_utc, format, log_list_id)
    }

    async fn import_hour(&self, station_id: i32, hour_start_utc: DateTime, content: &str, log_list_id: i32) -> Result<LogHourDto> {
        lock(&self.state).import_hour(station_id, hour_start_utc, content, log_list_id)
    }

    // ------------------------------------------------------------------ voix

    async fn set_overlay(&self, _station_id: i32, entry_id: i64, overlay: Option<&VoiceOverlayDto>) -> Result<LogHourDto> {
        lock(&self.state).set_overlay(entry_id, overlay)
    }

    async fn insert_voice_track(
        &self,
        _station_id: i32,
        anchor_entry_id: i64,
        before: bool,
        track: &VoiceTrackDto,
        previous_cues: Option<&CuePointsDto>,
        duck: Option<&VoiceDuckDto>,
    ) -> Result<LogHourDto> {
        lock(&self.state).insert_voice_track(anchor_entry_id, before, track, previous_cues, duck)
    }

    async fn get_voice_track_schedule(&self, station_id: i32, from: NaiveDate, days: i32) -> Result<VoiceTrackScheduleDto> {
        lock(&self.state).voice_schedule(station_id, from, days)
    }

    async fn fill_voice_slot(&self, _station_id: i32, slot_entry_id: i64, request: &VoiceSlotFillRequest) -> Result<LogHourDto> {
        let lookup = {
            let state = lock(&self.state);
            state.find_slot(slot_entry_id)?;
            state.options.voice_lookup.clone()
        };
        let id = request.media_item_id;
        let voice = match lookup {
            Some(lookup) => blocking(move || lookup(id)).await.flatten(),
            None => None,
        };
        lock(&self.state).fill_voice_slot(slot_entry_id, request, voice)
    }

    async fn clear_voice_slot(&self, _station_id: i32, slot_entry_id: i64) -> Result<LogHourDto> {
        lock(&self.state).clear_voice_slot(slot_entry_id)
    }
}
