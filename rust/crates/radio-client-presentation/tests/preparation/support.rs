//! Magasins de programmation en memoire et gestes des tests, comme `FakeProgrammingStore` et `FakeClockMediaStore` du C#.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard},
};

use async_trait::async_trait;
use chrono::NaiveDate;
use radio_client_core::{Error, Result, log_store::LogStore, media_store::MediaStore};
use radio_client_presentation::{
    abstractions::{LocalEvent, Subscription},
    services::StubDialogService,
};
use radio_contracts::{
    AdCampaignDto, AdCampaignPlayDto, AdCampaignReportDto, AdCampaignSlotDto, CategoryDto, CategoryRuleDto, ClockDto, ClockSlotDto,
    ClockSlotKind, CuePointsDto, DateTime, GenerationReportDto, GridAssignmentDto, GridExceptionDto, ItemKind, LogHourDto, LogListDto,
    MediaDetailDto, MediaHistoryDto, MediaItemDto, MediaPageDto, MediaQueryDto, MediaTreeDto, MediaUpdateRequest, MusicTemplateDto,
    MusicTemplateSlotDto, PickSourceDto, RotationRulesDto,
};
use radio_ui::{
    model::{Command, ToValue},
    value::Value,
};
use tokio::sync::Notify;

use crate::harness::wait_until;

pub const MINUTE: i32 = 60_000;

/// Fait l'action comme le bouton, jusqu'au bout : rien si elle est grisee.
#[track_caller]
pub fn run(command: &Command) -> bool {
    run_with(command, Value::Null)
}

#[track_caller]
pub fn run_with(command: &Command, parameter: impl ToValue) -> bool {
    let done = command.execute(&parameter.to_value());
    wait_until("la fin d'une action", || !command.is_running());
    done
}

pub fn can(command: &Command) -> bool {
    can_with(command, Value::Null)
}

pub fn can_with(command: &Command, parameter: impl ToValue) -> bool {
    command.can_execute(&parameter.to_value())
}

/// Element d'une liste observable, qui doit y etre.
#[track_caller]
pub fn find<T: Clone + 'static>(items: &radio_ui::model::ObservableList<T>, wanted: impl Fn(&T) -> bool) -> T {
    items
        .with(|items| items.iter().find(|item| wanted(item)).cloned())
        .expect("absent de la liste")
}

/// Ce qu'un evenement a dit, tant que l'abonnement est garde.
pub fn seen<T: Clone + 'static>(event: &LocalEvent<T>) -> (Rc<RefCell<Vec<T>>>, Subscription) {
    let seen: Rc<RefCell<Vec<T>>> = Rc::default();
    let store = seen.clone();
    let subscription = event.subscribe(move |value| store.borrow_mut().push(value.clone()));
    (seen, subscription)
}

pub fn dialogs() -> Rc<StubDialogService> {
    Rc::new(StubDialogService::default())
}

pub fn date(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}

pub fn cat(id: i32) -> PickSourceDto {
    PickSourceDto {
        category_id: Some(id),
        ..PickSourceDto::default()
    }
}

pub fn category(id: i32, code: &str, name: &str, kind: ItemKind, color: Option<&str>) -> CategoryDto {
    CategoryDto {
        id,
        station_id: 1,
        code: code.to_owned(),
        name: name.to_owned(),
        kind,
        color: color.map(str::to_owned),
        ..CategoryDto::default()
    }
}

pub fn template_slot(id: i32, position: i32, label: &str, category_id: i32, block: i32) -> MusicTemplateSlotDto {
    MusicTemplateSlotDto {
        id,
        position,
        label: Some(label.to_owned()),
        source: cat(category_id),
        block,
    }
}

pub fn clock_slot(id: i32, position: i32, kind: ClockSlotKind, label: &str) -> ClockSlotDto {
    ClockSlotDto {
        id,
        position,
        kind,
        label: Some(label.to_owned()).filter(|label| !label.is_empty()),
        ..ClockSlotDto::default()
    }
}

pub fn screen(id: i32, code: &str, name: &str, minute: i32, sort_order: i32, target_ms: Option<i32>) -> LogListDto {
    LogListDto {
        id,
        station_id: 1,
        code: code.to_owned(),
        name: name.to_owned(),
        insert_offset_min: Some(minute),
        sort_order,
        target_ms,
    }
}

/// Repere top horaire, jingle fixe (#900), un hit, remplissage jusqu'a 30:00, repere 30:00, remplissage jusqu'a la fin.
fn standard() -> Vec<ClockSlotDto> {
    vec![
        ClockSlotDto {
            timing: 1,
            ..clock_slot(1, 0, ClockSlotKind::Marker, "Top")
        },
        ClockSlotDto {
            media_item_id: Some(900),
            ..clock_slot(2, 1, ClockSlotKind::Item, "Jingle")
        },
        ClockSlotDto {
            source: cat(1),
            ..clock_slot(3, 2, ClockSlotKind::Pick, "Hit")
        },
        ClockSlotDto {
            fill_until_ms: Some(30 * MINUTE),
            ..clock_slot(4, 3, ClockSlotKind::Fill, "Bloc 1")
        },
        ClockSlotDto {
            timing: 1,
            offset_ms: 30 * MINUTE,
            ..clock_slot(5, 4, ClockSlotKind::Marker, "Milieu")
        },
        ClockSlotDto {
            block: 2,
            ..clock_slot(6, 5, ClockSlotKind::Fill, "Bloc 2")
        },
    ]
}

pub fn clock(id: i32, code: &str, name: &str, color: &str, slots: Vec<ClockSlotDto>) -> ClockDto {
    ClockDto {
        id,
        station_id: 1,
        code: code.to_owned(),
        name: name.to_owned(),
        color: Some(color.to_owned()),
        slots,
        ..ClockDto::default()
    }
}

/// Liste, jour, heure, rotation.
pub type GridKey = (i32, i32, i32, String);

pub fn key(list: i32, day: i32, hour: i32, rotation: &str) -> GridKey {
    (list, day, hour, rotation.to_owned())
}

/// Ce que le serveur bouchonne sait, et ce qu'on lui a demande.
pub struct State {
    pub calls: Vec<String>,
    /// Horloges envoyees, dans l'ordre.
    pub sent: Vec<ClockDto>,
    pub grid: BTreeMap<GridKey, i32>,
    pub grid_sequences: BTreeMap<GridKey, i32>,
    pub categories: Vec<CategoryDto>,
    pub templates: Vec<MusicTemplateDto>,
    pub campaigns: Vec<AdCampaignDto>,
    pub rules: RotationRulesDto,
    pub category_rules: BTreeMap<i32, CategoryRuleDto>,
    pub exceptions: Vec<GridExceptionDto>,
    pub lists: Vec<LogListDto>,
    pub clocks: Vec<ClockDto>,
    pub fail_on_save: Option<Error>,
    /// Lectures refusees, par leur nom (« templates »).
    pub fail_on_read: BTreeSet<&'static str>,
    /// Le serveur connait les creneaux Condition (contrat 1.30).
    pub knows_conditions: bool,
    /// Il annonce 1.30 mais perd les cas.
    pub loses_cases: bool,
    /// Le serveur sait supprimer une sequence (contrat 1.28).
    pub deletes_templates: bool,
    /// Reponse a une suppression, au lieu de la sequence supprimee.
    pub delete_answer: Option<Error>,
    /// Ce que le serveur fait d'une suppression avant de repondre ; rien : il la supprime.
    pub on_delete: Option<fn(&mut State, i32)>,
    next_id: i32,
}

/// Magasin de programmation en memoire.
pub struct ProgrammingStore {
    state: Mutex<State>,
    held: Mutex<BTreeMap<&'static str, Arc<Notify>>>,
}

impl ProgrammingStore {
    pub fn new() -> Arc<Self> {
        let grid = (0..7).flat_map(|day| (0..24).map(move |hour| (key(0, day, hour, "default"), 1)));
        let mut grid: BTreeMap<_, _> = grid.collect();
        grid.insert(key(0, 1, 7, "w1of2"), 2);
        let booking = |day_of_week, hour, count| AdCampaignSlotDto {
            day_of_week,
            hour,
            log_list_id: 7,
            count,
        };
        let state = State {
            calls: Vec::new(),
            sent: Vec::new(),
            grid,
            grid_sequences: BTreeMap::new(),
            categories: vec![
                category(1, "HIT", "Hits", ItemKind::Music, Some("#E8A33D")),
                category(2, "GOLD", "Gold", ItemKind::Music, Some("#4A90E2")),
                category(3, "JINGLE", "Jingles", ItemKind::Jingle, None),
                category(4, "ALBUM", "Titres d'album", ItemKind::Music, None),
            ],
            templates: vec![
                MusicTemplateDto {
                    id: 11,
                    station_id: 1,
                    code: "JOURNEE".to_owned(),
                    name: "Journée".to_owned(),
                    notes: None,
                    slots: vec![
                        template_slot(1, 0, "HIT", 1, 1),
                        template_slot(2, 1, "GOLD", 2, 1),
                        template_slot(3, 2, "GOLD", 2, 2),
                    ],
                    ..MusicTemplateDto::default()
                },
                MusicTemplateDto {
                    id: 12,
                    station_id: 1,
                    code: "NUIT".to_owned(),
                    name: "Nuit".to_owned(),
                    notes: Some("gold".to_owned()),
                    slots: vec![template_slot(4, 0, "GOLD", 2, 1)],
                    ..MusicTemplateDto::default()
                },
            ],
            campaigns: vec![
                AdCampaignDto {
                    id: 21,
                    station_id: 1,
                    name: "Garage Martin".to_owned(),
                    advertiser: Some("Garage Martin SARL".to_owned()),
                    media_item_id: 501,
                    start_date: date(2026, 10, 5),
                    end_date: date(2026, 10, 18),
                    priority: 3,
                    is_active: true,
                    notes: None,
                    slots: vec![booking(1, 8, 1), booking(1, 9, 2), booking(2, 8, 1)],
                    media_title: Some("Spot Garage Martin".to_owned()),
                    media_duration_ms: Some(20_000),
                },
                AdCampaignDto {
                    id: 22,
                    station_id: 1,
                    name: "Soldes (terminée)".to_owned(),
                    advertiser: Some("Galerie".to_owned()),
                    media_item_id: 502,
                    start_date: date(2026, 1, 5),
                    end_date: date(2026, 1, 25),
                    priority: 1,
                    is_active: false,
                    notes: None,
                    slots: vec![booking(1, 8, 1)],
                    media_title: Some("Spot Soldes".to_owned()),
                    media_duration_ms: Some(15_000),
                },
            ],
            rules: RotationRulesDto {
                artist_separation_min: 60,
                title_separation_min: 180,
                album_separation_min: 30,
                no_consecutive_slow: true,
                slow_energy_max: 3,
                random_window_percent: 15,
                hour_tolerance_sec: 30,
                ..RotationRulesDto::default()
            },
            category_rules: BTreeMap::from([(
                3,
                CategoryRuleDto {
                    category_id: 3,
                    title_separation_min: Some(0),
                    artist_separation_min: Some(0),
                    track_separation_min: Some(0),
                    ..CategoryRuleDto::default()
                },
            )]),
            exceptions: Vec::new(),
            lists: vec![LogListDto::main(1), screen(7, "PUB15", "Écran pub H15", 15, 1, None)],
            clocks: vec![
                clock(1, "STD", "Standard", "#4A90E2", standard()),
                clock(2, "MATIN", "Matinale", "#E8A33D", Vec::new()),
            ],
            fail_on_save: None,
            fail_on_read: BTreeSet::new(),
            knows_conditions: false,
            loses_cases: false,
            deletes_templates: false,
            delete_answer: None,
            on_delete: None,
            next_id: 100,
        };
        Arc::new(Self {
            state: Mutex::new(state),
            held: Mutex::default(),
        })
    }

    /// Le prochain appel de ce nom attend `notify_one` avant de repondre.
    pub fn hold(&self, what: &'static str) -> Arc<Notify> {
        let gate = Arc::new(Notify::new());
        self.held.lock().unwrap().insert(what, gate.clone());
        gate
    }

    async fn pass(&self, what: &str) {
        let gate = self.held.lock().unwrap().remove(what);
        if let Some(gate) = gate {
            gate.notified().await;
        }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn calls(&self) -> Vec<String> {
        self.state().calls.clone()
    }

    pub fn called(&self, start: &str) -> usize {
        self.state().calls.iter().filter(|call| call.starts_with(start)).count()
    }

    pub fn clock_of(&self, code: &str) -> ClockDto {
        self.state().clocks.iter().find(|clock| clock.code == code).unwrap().clone()
    }
}

impl State {
    fn note(&mut self, call: impl Into<String>) {
        self.calls.push(call.into());
    }

    fn save(&mut self, call: String) -> Result<()> {
        self.note(call);
        self.fail_on_save.clone().map_or(Ok(()), Err)
    }

    fn read(&mut self, what: &'static str) -> Result<()> {
        self.note(what);
        if self.fail_on_read.contains(what) {
            return Err(Error::InvalidOperation("base injoignable".to_owned()));
        }
        Ok(())
    }

    fn next(&mut self) -> i32 {
        self.next_id += 1;
        self.next_id
    }
}

fn elsewhere<T>() -> Result<T> {
    Err(Error::NotSupported("log".to_owned()))
}

#[async_trait]
impl LogStore for ProgrammingStore {
    async fn get_hours(&self, _station: i32, _from: DateTime, _to: DateTime) -> Result<Vec<LogHourDto>> {
        Ok(Vec::new())
    }

    async fn replace_entry(&self, _station: i32, _entry: i64) -> Result<LogHourDto> {
        elsewhere()
    }

    async fn remove_entry(&self, _station: i32, _entry: i64) -> Result<LogHourDto> {
        elsewhere()
    }

    async fn move_entry(&self, _station: i32, _entry: i64, _position: i32) -> Result<LogHourDto> {
        elsewhere()
    }

    async fn generate(&self, _station: i32, _from: DateTime, _to: DateTime, _overwrite: bool) -> Result<GenerationReportDto> {
        elsewhere()
    }

    async fn regenerate_hour(&self, _station: i32, _hour: DateTime) -> Result<GenerationReportDto> {
        elsewhere()
    }

    async fn insert_entry(&self, _station: i32, _hour: DateTime, _position: i32, _media: i64) -> Result<LogHourDto> {
        elsewhere()
    }

    async fn get_lists(&self, _station: i32) -> Result<Vec<LogListDto>> {
        let mut state = self.state();
        state.read("lists")?;
        Ok(state.lists.clone())
    }

    async fn get_clocks(&self, _station: i32) -> Result<Vec<ClockDto>> {
        let mut state = self.state();
        state.read("clocks")?;
        Ok(state.clocks.clone())
    }

    fn supports_condition_slots(&self) -> bool {
        self.state().knows_conditions
    }

    async fn save_clock(&self, clock: &ClockDto) -> Result<ClockDto> {
        let mut state = self.state();
        state.save(format!("saveclock:{}:{}:{}", clock.id, clock.code, clock.slots.len()))?;
        state.sent.push(clock.clone());
        let known = state.clocks.iter().position(|c| c.id == clock.id);
        let known = known.or_else(|| state.clocks.iter().position(|c| c.code == clock.code));
        let id = match known {
            Some(index) => state.clocks.remove(index).id,
            None => state.next(),
        };
        let mut saved = ClockDto { id, ..clock.clone() };
        for (index, slot) in saved.slots.iter_mut().enumerate() {
            slot.position = index as i32;
            if slot.id == 0 {
                slot.id = state.next();
            }
            if state.loses_cases {
                slot.branches = None;
            }
        }
        state.clocks.push(saved.clone());
        Ok(saved)
    }

    async fn delete_clock(&self, _station: i32, id: i32) -> Result<bool> {
        let mut state = self.state();
        state.save(format!("rmclock:{id}"))?;
        state.clocks.retain(|clock| clock.id != id);
        Ok(true)
    }

    async fn get_grid(&self, _station: i32, list: i32) -> Result<Vec<GridAssignmentDto>> {
        self.pass("grid").await;
        let mut state = self.state();
        state.read("grid")?;
        let cells = state.grid.iter().filter(|(key, _)| key.0 == list);
        Ok(cells
            .map(|(key, clock_id)| GridAssignmentDto {
                day_of_week: key.1,
                hour: key.2,
                clock_id: *clock_id,
                rotation: key.3.clone(),
                log_list_id: list,
                music_template_id: state.grid_sequences.get(key).copied(),
            })
            .collect())
    }

    async fn set_grid(&self, _station: i32, cells: &[GridAssignmentDto]) -> Result<()> {
        self.pass("setgrid").await;
        let mut state = self.state();
        state.save(format!("setgrid:{}", cells.len()))?;
        for cell in cells {
            let key = key(cell.log_list_id, cell.day_of_week, cell.hour, &cell.rotation);
            state.grid_sequences.remove(&key);
            if cell.clock_id == 0 {
                state.grid.remove(&key);
                continue;
            }
            if let Some(sequence) = cell.music_template_id {
                state.grid_sequences.insert(key.clone(), sequence);
            }
            state.grid.insert(key, cell.clock_id);
        }
        Ok(())
    }

    async fn get_exceptions(&self, _station: i32, list: i32) -> Result<Vec<GridExceptionDto>> {
        let state = self.state();
        Ok(state.exceptions.iter().filter(|e| e.log_list_id == list).cloned().collect())
    }

    async fn add_exception(&self, _station: i32, exception: &GridExceptionDto) -> Result<GridExceptionDto> {
        let mut state = self.state();
        let hour = exception.hour.map_or_else(String::new, |hour| hour.to_string());
        let sequence = exception.music_template_id.map_or_else(String::new, |id| format!(":seq{id}"));
        state.save(format!("exception:{}:{hour}:{}{sequence}", exception.date, exception.clock_id))?;
        let saved = GridExceptionDto {
            id: state.next(),
            ..exception.clone()
        };
        state.exceptions.push(saved.clone());
        Ok(saved)
    }

    async fn remove_exception(&self, _station: i32, id: i32) -> Result<bool> {
        let mut state = self.state();
        state.save(format!("rmexception:{id}"))?;
        state.exceptions.retain(|e| e.id != id);
        Ok(true)
    }

    async fn get_templates(&self, _station: i32) -> Result<Vec<MusicTemplateDto>> {
        self.pass("templates").await;
        let mut state = self.state();
        state.read("templates")?;
        Ok(state.templates.clone())
    }

    async fn save_template(&self, template: &MusicTemplateDto) -> Result<MusicTemplateDto> {
        self.pass("savetemplate").await;
        let mut state = self.state();
        state.save(format!("savetemplate:{}:{}:{}", template.id, template.code, template.slots.len()))?;
        if template.slots.is_empty() {
            return Err(Error::InvalidArgument(
                "Une séquence musicale doit avoir au moins un créneau.".to_owned(),
            ));
        }
        let known = state.templates.iter().position(|t| t.id == template.id);
        if template.id > 0 && known.is_none() {
            return Err(Error::InvalidOperation(format!(
                "La séquence {} n'existe plus dans cette station : pour la garder, Dupliquer.",
                template.code
            )));
        }
        let known = known.or_else(|| state.templates.iter().position(|t| t.code == template.code));
        let id = match known {
            Some(index) => state.templates.remove(index).id,
            None => state.next(),
        };
        let mut saved = MusicTemplateDto {
            id,
            delete_blockers: state.deletes_templates.then(Vec::new),
            ..template.clone()
        };
        for slot in saved.slots.iter_mut().filter(|slot| slot.id == 0) {
            slot.id = state.next();
        }
        state.templates.push(saved.clone());
        Ok(saved)
    }

    fn deletes_templates(&self) -> bool {
        self.state().deletes_templates
    }

    async fn delete_template(&self, _station: i32, id: i32) -> Result<MusicTemplateDto> {
        let gone = {
            let mut state = self.state();
            state.note(format!("rmtemplate:{id}"));
            let gone = state.templates.iter().find(|t| t.id == id).cloned();
            match state.on_delete {
                Some(react) => react(&mut state, id),
                None => state.templates.retain(|t| t.id != id),
            }
            gone
        };
        self.pass("rmtemplate").await;
        self.state().delete_answer.clone().map_or_else(|| Ok(gone.unwrap_or_default()), Err)
    }

    async fn get_categories(&self, _station: i32) -> Result<Vec<CategoryDto>> {
        let mut state = self.state();
        state.read("categories")?;
        Ok(state.categories.clone())
    }

    async fn get_campaigns(&self, _station: i32, include_ended: bool) -> Result<Vec<AdCampaignDto>> {
        self.pass("campaigns").await;
        let mut state = self.state();
        state.note(format!("campaigns:{include_ended}"));
        let campaigns = state.campaigns.iter();
        Ok(campaigns
            .filter(|c| include_ended || c.end_date >= date(2026, 9, 1))
            .cloned()
            .collect())
    }

    async fn save_campaign(&self, campaign: &AdCampaignDto) -> Result<AdCampaignDto> {
        self.pass("savecampaign").await;
        let mut state = self.state();
        let count: i32 = campaign.slots.iter().map(|slot| slot.count).sum();
        state.save(format!("savecampaign:{}:{}:{count}", campaign.id, campaign.name))?;
        if campaign.media_item_id == 999 {
            return Err(Error::InvalidArgument(
                "Spot #999 introuvable dans la médiathèque de la station.".to_owned(),
            ));
        }
        let known = state.campaigns.iter().position(|c| c.id == campaign.id);
        let id = match known {
            Some(index) => state.campaigns.remove(index).id,
            None => state.next(),
        };
        let saved = AdCampaignDto {
            id,
            media_title: Some(format!("Spot #{}", campaign.media_item_id)),
            media_duration_ms: Some(20_000),
            ..campaign.clone()
        };
        state.campaigns.push(saved.clone());
        Ok(saved)
    }

    async fn delete_campaign(&self, _station: i32, id: i32) -> Result<bool> {
        let mut state = self.state();
        state.save(format!("rmcampaign:{id}"))?;
        state.campaigns.retain(|c| c.id != id);
        Ok(true)
    }

    async fn campaign_report(&self, _station: i32, id: i32, from: DateTime, to: DateTime) -> Result<AdCampaignReportDto> {
        self.pass("report").await;
        self.state().note(format!(
            "report:{id}:{}:{}",
            from.naive().format("%Y-%m-%d %H"),
            to.naive().format("%Y-%m-%d %H")
        ));
        let play = |minutes: i64, played_ms, source: &str, note: Option<&str>| AdCampaignPlayDto {
            started_at_utc: from.add_ms(minutes * i64::from(MINUTE)),
            played_ms,
            source: source.to_owned(),
            note: note.map(str::to_owned),
        };
        Ok(AdCampaignReportDto {
            campaign_id: id,
            name: "Garage Martin".to_owned(),
            media_item_id: 501,
            media_title: "Spot Garage Martin".to_owned(),
            from_utc: from,
            to_utc: to,
            booked: 8,
            played: 3,
            plays: vec![
                play(8 * 60 + 15, 20_000, "server", None),
                play(9 * 60 + 15, 20_000, "server", None),
                play(32 * 60, 19_500, "client", Some("coupé")),
            ],
        })
    }

    async fn get_rules(&self, _station: i32) -> Result<RotationRulesDto> {
        self.pass("rules").await;
        let mut state = self.state();
        state.read("rules")?;
        Ok(state.rules.clone())
    }

    async fn save_rules(&self, _station: i32, rules: &RotationRulesDto) -> Result<()> {
        self.pass("saverules").await;
        let mut state = self.state();
        state.save("saverules".to_owned())?;
        if !(1..=100).contains(&rules.random_window_percent) {
            return Err(Error::InvalidArgument("La fenêtre de tirage est entre 1 et 100 %.".to_owned()));
        }
        state.rules = rules.clone();
        Ok(())
    }

    async fn get_category_rules(&self, _station: i32) -> Result<Vec<CategoryRuleDto>> {
        Ok(self.state().category_rules.values().cloned().collect())
    }

    async fn save_category_rule(&self, rule: &CategoryRuleDto) -> Result<()> {
        let mut state = self.state();
        let what = match rule.track_separation_min {
            _ if rule.is_empty() => "empty".to_owned(),
            Some(minutes) => minutes.to_string(),
            None => "-".to_owned(),
        };
        state.note(format!("savecatrule:{}:{what}", rule.category_id));
        if rule.is_empty() {
            state.category_rules.remove(&rule.category_id);
        } else {
            state.category_rules.insert(rule.category_id, rule.clone());
        }
        Ok(())
    }
}

/// Mediatheque bouchonnee : recherche par texte et categorie, fiche avec duree d'antenne.
pub struct ClockMediaStore {
    pub calls: Mutex<Vec<String>>,
    pub items: Mutex<Vec<MediaItemDto>>,
    /// Aucune reponse tant que c'est vrai.
    pub is_down: std::sync::atomic::AtomicBool,
}

pub fn item(id: i64, kind: ItemKind, category_id: i32, artist: &str, title: &str, seconds: i32) -> MediaItemDto {
    cued(id, kind, category_id, artist, title, seconds, (0, seconds * 1000))
}

fn cued(id: i64, kind: ItemKind, category_id: i32, artist: &str, title: &str, seconds: i32, cues: (i32, i32)) -> MediaItemDto {
    MediaItemDto {
        id,
        station_id: 1,
        kind,
        category_id: Some(category_id),
        title: title.to_owned(),
        artist: artist.to_owned(),
        duration_ms: seconds * 1000,
        cues: CuePointsDto {
            cue_in_ms: cues.0,
            cue_out_ms: Some(cues.1),
            ..CuePointsDto::default()
        },
        file_path: format!("/a/{id}.wav"),
        added_at: DateTime::utc_now(),
        ..MediaItemDto::default()
    }
}

impl ClockMediaStore {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::default(),
            items: Mutex::new(vec![
                item(900, ItemKind::Jingle, 3, "", "Jingle top horaire", 8),
                item(901, ItemKind::Jingle, 3, "", "Jingle court", 4),
                cued(1, ItemKind::Music, 1, "Artiste", "Hit A", 200, (1000, 181_000)),
                cued(2, ItemKind::Music, 1, "Artiste", "Hit B", 220, (0, 200_000)),
                item(3, ItemKind::Music, 2, "Gold", "Gold A", 240),
            ]),
            is_down: false.into(),
        })
    }

    pub fn called(&self, call: &str) -> usize {
        self.calls.lock().unwrap().iter().filter(|c| *c == call).count()
    }

    fn answer(&self, call: String) -> Result<()> {
        self.calls.lock().unwrap().push(call);
        if self.is_down.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(Error::Http("base injoignable".to_owned()));
        }
        Ok(())
    }
}

#[async_trait]
impl MediaStore for ClockMediaStore {
    async fn tree(&self) -> Result<MediaTreeDto> {
        elsewhere()
    }

    async fn page(&self, query: &MediaQueryDto) -> Result<MediaPageDto> {
        let text = query.text.clone().unwrap_or_default().to_lowercase();
        let id = query.category_id.map_or_else(String::new, |id| id.to_string());
        self.answer(format!("page:{text}:{id}"))?;
        let items = self.items.lock().unwrap();
        let found = items.iter().filter(|item| {
            query.category_id.is_none_or(|id| item.category_id == Some(id))
                && query.kind.is_none_or(|kind| item.kind == kind)
                && (item.title.to_lowercase().contains(&text) || item.artist.to_lowercase().contains(&text))
        });
        let items: Vec<_> = found.cloned().collect();
        Ok(MediaPageDto {
            total: items.len() as i32,
            skip: 0,
            items,
        })
    }

    async fn detail(&self, id: i64) -> Result<Option<MediaDetailDto>> {
        self.answer(format!("detail:{id}"))?;
        let items = self.items.lock().unwrap();
        Ok(items.iter().find(|item| item.id == id).map(|item| MediaDetailDto {
            id,
            station_id: 1,
            kind: item.kind,
            category_id: item.category_id,
            title: item.title.clone(),
            artist: item.artist.clone(),
            is_enabled: true,
            file_path: item.file_path.clone(),
            duration_ms: item.duration_ms,
            cues: item.cues.clone(),
            ..MediaDetailDto::default()
        }))
    }

    async fn history(&self, _id: i64, _take: i32) -> Result<Option<MediaHistoryDto>> {
        elsewhere()
    }

    async fn update(&self, _id: i64, _request: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        elsewhere()
    }

    async fn categories(&self) -> Result<Vec<CategoryDto>> {
        Ok(Vec::new())
    }
}
