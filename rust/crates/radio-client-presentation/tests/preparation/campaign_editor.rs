//! Onglet CAMPAGNES : liste, passages par ecran, compteurs, creation, enregistrement, rapport.

use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use chrono::NaiveDate;
use radio_client_core::{Error, Result, media_store::MediaStore};
use radio_client_presentation::{
    programming::{CampaignPageViewModel, CampaignStatus},
    services::{ConfirmSeverity, StubDialogService},
    view_models::{CampaignCellViewModel, CampaignEditorViewModel, DayValue, LogListItem, SpotChoice},
};
use radio_contracts::{
    AdCampaignDto, AdCampaignSlotDto, CategoryDto, DateTime, ItemKind, LogListDto, MediaDetailDto, MediaHistoryDto, MediaItemDto,
    MediaPageDto, MediaQueryDto, MediaTreeDto, MediaUpdateRequest, TimeZone,
};
use radio_ui::value::Value;

use crate::{
    harness::{settle, wait, wait_until},
    support::{ProgrammingStore, can, date, dialogs, find, item, run, run_with, seen},
};

/// Mediatheque de trois spots et un titre.
struct SpotStore {
    items: Mutex<Vec<MediaItemDto>>,
}

impl SpotStore {
    fn new() -> Arc<Self> {
        let spot = |id, title, seconds| item(id, ItemKind::Ad, 7, "", title, seconds);
        Arc::new(Self {
            items: Mutex::new(vec![
                spot(501, "Spot Garage Martin", 20),
                spot(502, "Spot Soldes", 15),
                spot(503, "Spot Auto-école", 30),
                item(1, ItemKind::Music, 7, "", "Titre", 200),
            ]),
        })
    }
}

fn unused<T>() -> Result<T> {
    Err(Error::NotSupported("media".to_owned()))
}

#[async_trait]
impl MediaStore for SpotStore {
    async fn tree(&self) -> Result<MediaTreeDto> {
        unused()
    }

    async fn page(&self, query: &MediaQueryDto) -> Result<MediaPageDto> {
        let mut items = self.items.lock().unwrap().clone();
        items.retain(|item| query.kind.is_none_or(|kind| kind == item.kind));
        Ok(MediaPageDto {
            total: items.len() as i32,
            skip: 0,
            items,
        })
    }

    async fn detail(&self, _id: i64) -> Result<Option<MediaDetailDto>> {
        unused()
    }

    async fn history(&self, _id: i64, _take: i32) -> Result<Option<MediaHistoryDto>> {
        unused()
    }

    async fn update(&self, _id: i64, _request: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        unused()
    }

    async fn categories(&self) -> Result<Vec<CategoryDto>> {
        Ok(Vec::new())
    }
}

struct Bench {
    vm: Rc<CampaignEditorViewModel>,
    store: Arc<ProgrammingStore>,
    media: Arc<SpotStore>,
    dialogs: Rc<StubDialogService>,
}

type CampaignCell = Rc<CampaignCellViewModel>;

impl Bench {
    fn with(store: Arc<ProgrammingStore>, media: Arc<SpotStore>) -> Self {
        let dialogs = dialogs();
        let vm = CampaignEditorViewModel::new(store.clone(), dialogs.clone(), 1, Some(media.clone()), TimeZone::UTC);
        let bench = Self { vm, store, media, dialogs };
        bench.load();
        bench
    }

    fn new() -> Self {
        Self::with(ProgrammingStore::new(), SpotStore::new())
    }

    fn load(&self) {
        let vm = self.vm.clone();
        wait(async move { vm.load().await });
    }

    fn reload(&self, lists: bool, spots: bool) {
        let vm = self.vm.clone();
        wait(async move { vm.reload_from_server(lists, spots).await });
    }

    fn page(&self, today: NaiveDate) -> Rc<CampaignPageViewModel> {
        CampaignPageViewModel::new(self.vm.clone(), move || today)
    }

    fn list_id(&self) -> i32 {
        self.vm.selected_list.get().unwrap().0.id
    }

    /// Case de l'ecran courant.
    fn cell(&self, day: i32, hour: i32) -> CampaignCell {
        let list = self.list_id();
        let cells = self.vm.all_cells();
        cells
            .into_iter()
            .find(|cell| (cell.day_of_week, cell.hour, cell.list_id) == (day, hour, list))
            .unwrap()
    }

    fn count(&self, day: i32, hour: i32) -> i32 {
        self.cell(day, hour).count.get()
    }

    fn toggle(&self, day: i32, hour: i32) {
        run_with(&self.vm.toggle_cell_command, Some(self.cell(day, hour)));
    }

    fn names(&self) -> Vec<String> {
        self.vm.campaigns.with(|all| all.iter().map(|c| c.name.clone()).collect())
    }

    fn shown(&self) -> String {
        self.vm.selected().map_or_else(String::new, |campaign| campaign.name.clone())
    }

    fn select(&self, name: &str) {
        self.vm.select(find(&self.vm.campaigns, |c| c.name == name).id);
    }

    fn choose_spot(&self, title: &str) {
        self.vm.selected_spot.set(Some(find(&self.vm.spots, |spot| spot.title == title)));
    }

    fn choose_list(&self, code: &str) {
        self.vm.selected_list.set(Some(find(&self.vm.lists, |list| list.0.code == code)));
    }

    fn screens(&self) -> Vec<String> {
        self.vm
            .screens()
            .iter()
            .map(|screen: &Rc<LogListItem>| screen.0.code.clone())
            .collect()
    }

    fn cells(&self, wanted: impl Fn(&CampaignCell) -> bool) -> Vec<CampaignCell> {
        self.vm.all_cells().into_iter().filter(|cell| wanted(cell)).collect()
    }

    fn status(&self) -> String {
        self.vm.status.get()
    }

    fn asked(&self) -> Vec<String> {
        self.dialogs.asked.borrow().clone()
    }
}

/// Une campagne de l'ecran PUB15, le lundi.
fn campaign(id: i32, name: &str, from: NaiveDate, to: NaiveDate, hour: i32) -> AdCampaignDto {
    AdCampaignDto {
        id,
        station_id: 1,
        name: name.to_owned(),
        advertiser: Some("Galerie".to_owned()),
        media_item_id: 502,
        start_date: from,
        end_date: to,
        priority: 1,
        is_active: true,
        slots: vec![AdCampaignSlotDto {
            day_of_week: 1,
            hour,
            log_list_id: 7,
            count: 1,
        }],
        media_title: Some("Spot Soldes".to_owned()),
        media_duration_ms: Some(15_000),
        ..AdCampaignDto::default()
    }
}

#[test]
fn load_shows_running_campaigns_ad_spots_and_the_bookings_of_the_first_screen() {
    let bench = Bench::new();
    let vm = &bench.vm;
    assert!(vm.loaded.get());
    assert_eq!(bench.names(), ["Garage Martin"]);
    let spots = vm
        .spots
        .with(|spots| spots.iter().map(|spot| spot.title.clone()).collect::<Vec<_>>());
    assert_eq!(spots, ["Spot Auto-école", "Spot Garage Martin", "Spot Soldes"]);
    assert_eq!(bench.shown(), "Garage Martin");
    assert_eq!(vm.selected_spot.get().unwrap().id, 501);
    assert_eq!(vm.spot_text(), "Spot Garage Martin (0:20)");
    assert_eq!(
        vm.selected_list.get().unwrap().0.code,
        "PUB15",
        "le premier ecran separe est propose d'abord"
    );
    assert_eq!((bench.count(1, 8), bench.count(1, 9)), (1, 2));
    assert_eq!(bench.cell(1, 9).text(), "×2");
    assert!(bench.cell(2, 8).is_booked());
    assert!(!bench.cell(3, 8).is_booked());
    assert_eq!(vm.weekly_bookings(), 4);
    assert_eq!(vm.period_bookings(), 8, "deux semaines completes");
    assert_eq!(vm.bookings_text.get(), "4 passages/semaine · 8 sur la période");
    assert_eq!(vm.period_days(), 14);
    assert!(!vm.is_dirty.get());
    assert_eq!(vm.first_booked_hour(), Some(8), "la grille s'ouvre sur la premiere reservation");
    assert_eq!(
        vm.summary_text(),
        "Garage Martin SARL · Spot Garage Martin (0:20) · du 05/10 au 18/10/2026 · 4 passages/semaine · 8 sur la période"
    );
    let tooltip = bench.cell(1, 9).tooltip();
    assert!(
        tooltip.starts_with("lundi 09h · Écran pub H15 : 2 spots · 0:40 (cette campagne)"),
        "{tooltip}"
    );
    assert_eq!(bench.status(), "1 campagne · 3 spots disponibles");

    vm.show_ended.set(true);
    wait_until("les campagnes terminees", || bench.names().len() == 2);
    assert_eq!(bench.names(), ["Garage Martin", "Soldes (terminée)"]);
    assert_eq!(bench.store.called("campaigns:true"), 1);
}

#[test]
fn cells_show_the_fill_of_each_screen_by_the_other_campaigns_of_the_period() {
    let store = ProgrammingStore::new();
    {
        let mut state = store.state();
        state.lists[1].target_ms = Some(45_000);
        let october = campaign(23, "Soldes d'octobre", date(2026, 10, 10), date(2026, 10, 31), 9);
        let winter = campaign(24, "Hiver", date(2026, 12, 1), date(2026, 12, 31), 8);
        state.campaigns.extend([october, winter]);
    }
    let bench = Bench::with(store, SpotStore::new());
    assert_eq!(bench.shown(), "Garage Martin");
    let nine = bench.cell(1, 9);
    assert_eq!(
        nine.others.get(),
        1,
        "« Soldes d'octobre » chevauche la periode et reserve le meme ecran"
    );
    assert_eq!(nine.others_text(), "+1");
    assert_eq!(nine.fill_ms.get(), 2 * 20_000 + 15_000);
    assert!(nine.is_overfull(), "55 s pour un ecran de 45 s");
    let tooltip = nine.tooltip();
    assert!(
        tooltip.contains("3 spots · 0:55 sur 0:45 (dont 2 de cette campagne)") && tooltip.contains("dépasse"),
        "{tooltip}"
    );
    assert_eq!(bench.cell(1, 8).others.get(), 0, "« Hiver » ne chevauche pas la periode");
}

/// La mediatheque liste aussi les elements perimes : un spot fini ne se reserve plus, un spot a venir si.
#[test]
fn ended_spots_are_not_offered_for_booking() {
    let media = SpotStore::new();
    {
        const DAY: i64 = 86_400_000;
        let mut items = media.items.lock().unwrap();
        items[1].end_date = Some(DateTime::utc_now().add_ms(-DAY));
        items[2].start_date = Some(DateTime::utc_now().add_ms(30 * DAY));
    }
    let bench = Bench::with(ProgrammingStore::new(), media);
    let mut spots = bench.vm.spots.with(|spots| spots.iter().map(|spot| spot.id).collect::<Vec<_>>());
    spots.sort_unstable();
    assert_eq!(spots, [501, 503]);
}

#[test]
fn cells_columns_rows_and_screens_edit_the_bookings_and_save_sends_them_all() {
    let bench = Bench::new();
    let vm = &bench.vm;
    bench.toggle(3, 8);
    assert_eq!(bench.count(3, 8), 1);
    run_with(&vm.add_pass_command, Some(bench.cell(3, 8)));
    assert_eq!(bench.count(3, 8), 2);
    bench.toggle(1, 9);
    assert!(
        !bench.cell(1, 9).is_booked(),
        "un clic libere la case, quel que soit le nombre de passages"
    );
    assert!(vm.is_dirty.get());
    assert_eq!(vm.weekly_bookings(), 4);

    let on_saturday = |cell: &CampaignCell| cell.day_of_week == 6;
    run_with(&vm.select_day_command, 6);
    assert!(bench.cells(on_saturday).iter().all(|cell| cell.count.get() == 1));
    run_with(&vm.select_day_command, 6);
    assert!(
        bench.cells(on_saturday).iter().all(|cell| cell.count.get() == 0),
        "la colonne pleine se libere"
    );
    run_with(&vm.select_hour_command, 12);
    assert!(bench.cells(|cell| cell.hour == 12).iter().all(|cell| cell.count.get() == 1));

    // Un autre ecran a sa propre colonne ; les compteurs additionnent tous les ecrans.
    let before = vm.weekly_bookings();
    assert_eq!(
        bench.screens(),
        ["PUB15"],
        "la liste principale n'y est que si on la choisit ou si la campagne y reserve"
    );
    bench.choose_list("MAIN");
    assert_eq!(bench.screens(), ["MAIN", "PUB15"]);
    assert_eq!(vm.columns.len(), 14);
    assert!(
        bench
            .cells(|cell| cell.list_id == LogListDto::MAIN_ID)
            .iter()
            .all(|cell| !cell.is_booked())
    );
    assert!(
        bench.cells(|cell| cell.list_id == 7).iter().any(|cell| cell.is_booked()),
        "PUB15 reste a cote"
    );
    bench.toggle(5, 18);
    assert_eq!(vm.weekly_bookings(), before + 1);
    assert_eq!(vm.list_coverage_text.get(), "1 case sur MAIN");
    run(&vm.clear_list_command);
    assert_eq!(vm.weekly_bookings(), before);
    bench.choose_list("PUB15");
    assert_eq!(bench.count(3, 8), 2, "la grille de l'ecran PUB15 est conservee");

    vm.priority.set(7);
    run(&vm.save_command);
    assert!(!vm.has_error.get(), "{}", bench.status());
    let saved = bench.store.state().campaigns.iter().find(|c| c.id == 21).unwrap().clone();
    assert_eq!(saved.priority, 7);
    let count = |day, hour| saved.slots.iter().find(|s| (s.day_of_week, s.hour) == (day, hour)).map(|s| s.count);
    assert_eq!((count(3, 8), count(1, 9)), (Some(2), None));
    assert_eq!(saved.slots.iter().filter(|slot| slot.hour == 12).count(), 7);
    assert!(saved.slots.iter().all(|slot| slot.log_list_id == 7));
    assert!(!vm.is_dirty.get());
    assert!(bench.status().contains("enregistrée"));
    assert!(bench.asked().is_empty(), "aucune confirmation quand il y a des passages");
}

#[test]
fn new_duplicate_validation_report_and_delete() {
    let bench = Bench::new();
    let (vm, store) = (&bench.vm, &bench.store);
    run(&vm.new_command);
    assert!(vm.is_new.get());
    assert_eq!(vm.title(), "Nouvelle campagne");
    assert!(bench.cells(|cell| cell.is_booked()).is_empty());
    assert!(vm.selected_spot.get().is_none());
    assert!(!can(&vm.report_command), "pas de rapport pour une campagne non enregistree");

    vm.name.set("Auto-école");
    run(&vm.save_command);
    assert!(vm.has_error.get());
    assert!(bench.status().contains("spot"));
    bench.choose_spot("Spot Auto-école");
    let start = vm.start_date.get().0;
    vm.end_date.set(DayValue(start.pred_opt().unwrap()));
    run(&vm.save_command);
    assert!(bench.status().contains("précède"));
    vm.end_date.set(DayValue(start + chrono::Days::new(6)));
    bench.dialogs.answer.set(false);
    run(&vm.save_command);
    assert_eq!(store.called("savecampaign:0"), 0);
    assert!(bench.asked().contains(&"Enregistrer une campagne sans passage ?".to_owned()));
    bench.toggle(1, 7);
    run(&vm.save_command);
    assert!(!vm.has_error.get(), "{}", bench.status());
    assert!(!vm.is_new.get());
    assert_eq!(bench.shown(), "Auto-école");
    let mut names = bench.names();
    names.sort();
    assert_eq!(names, ["Auto-école", "Garage Martin"]);
    assert_eq!(vm.period_bookings(), 1);

    // Erreur du serveur : les modifications restent.
    vm.spots.push(Rc::new(SpotChoice {
        id: 999,
        title: "Fantôme".to_owned(),
        duration_ms: 1000,
    }));
    bench.choose_spot("Fantôme");
    run(&vm.save_command);
    assert!(vm.has_error.get());
    assert!(bench.status().contains("introuvable"));
    assert!(vm.is_dirty.get());
    run(&vm.revert_command);
    assert_eq!(vm.selected_spot.get().unwrap().id, 503);

    run(&vm.duplicate_command);
    assert!(vm.is_new.get());
    assert_eq!(vm.name.get(), "Auto-école (copie)");
    assert!(bench.cell(1, 7).is_booked());
    assert!(!can(&vm.revert_command), "une copie non touchee n'a rien a annuler");
    run(&vm.new_command);

    // Dupliquer une campagne modifiee demande d'abord.
    bench.dialogs.answer.set(true);
    bench.select("Auto-école");
    vm.name.set("Auto-école du port");
    bench.dialogs.answer.set(false);
    run(&vm.duplicate_command);
    assert!(!vm.is_new.get());
    assert_eq!(vm.name.get(), "Auto-école du port", "rien n'est perdu");
    bench.dialogs.answer.set(true);
    run(&vm.duplicate_command);
    assert!(vm.is_new.get());
    assert_eq!(vm.name.get(), "Auto-école (copie)");

    // Rapport de la periode de la campagne, en UTC dans ce test.
    bench.dialogs.answer.set(true);
    bench.select("Garage Martin");
    run(&vm.report_command);
    assert_eq!(store.called("report:21:2026-10-05 00:2026-10-19 00"), 1);
    assert_eq!(
        vm.report_text.get(),
        "8 passages réservés · 3 diffusés du 05/10/2026 au 18/10/2026 (37 %)"
    );
    assert_eq!(vm.report_lines.len(), 3);
    assert_eq!(vm.report_lines.get(0).unwrap(), "mar. 06/10/2026 08:00:00  0:19  client  coupé");

    bench.dialogs.answer.set(false);
    run(&vm.delete_command);
    assert_eq!(vm.campaigns.len(), 2);
    bench.dialogs.answer.set(true);
    run(&vm.delete_command);
    assert_eq!(store.called("rmcampaign:21"), 1);
    assert_eq!(bench.names(), ["Auto-école"]);
    assert_eq!(bench.shown(), "Auto-école");
}

#[test]
fn leaving_an_edited_campaign_asks_and_names_it() {
    let store = ProgrammingStore::new();
    let other = campaign(23, "Soldes d'octobre", date(2026, 10, 10), date(2026, 10, 31), 9);
    store.state().campaigns.push(other);
    let bench = Bench::with(store, SpotStore::new());
    let page = bench.page(date(2026, 10, 12));
    let line = |name: &str| find(&page.items, |item| item.name() == name);
    bench.vm.priority.set(9);
    bench.dialogs.answer.set(false);
    page.set_selected_item(Some(line("Soldes d'octobre")));
    assert_eq!(bench.shown(), "Garage Martin");
    assert_eq!(
        page.selected_item().unwrap().name(),
        "Garage Martin",
        "la liste revient sur la campagne en cours"
    );
    assert_eq!(bench.vm.priority.get(), 9);
    {
        let asked = bench.dialogs.confirmations.borrow();
        let request = asked.last().unwrap();
        assert_eq!(request.question, "Abandonner les modifications de la campagne « Garage Martin » ?");
        assert_eq!(
            (request.severity, request.safe_choice.as_str()),
            (ConfirmSeverity::Destructive, "Continuer l'édition")
        );
    }
    bench.dialogs.answer.set(true);
    page.set_selected_item(Some(line("Soldes d'octobre")));
    assert_eq!(bench.shown(), "Soldes d'octobre");
    assert!(line("Soldes d'octobre").is_selected.get() && !line("Garage Martin").is_selected.get());
    assert!(!bench.vm.is_dirty.get());
    run(&bench.vm.new_command);
    assert!(page.selected_item().is_none(), "une campagne neuve n'est pas dans la liste");
}

#[test]
fn the_list_is_grouped_by_state_with_its_words() {
    let store = ProgrammingStore::new();
    {
        let mut state = store.state();
        let day = |day| date(2026, 10, day);
        let mut suspended = campaign(26, "Arrêtée", day(1), day(31), 8);
        suspended.is_active = false;
        suspended.slots.clear();
        suspended.advertiser = None;
        state.campaigns = vec![
            campaign(20, "Finie tôt", date(2026, 9, 1), date(2026, 9, 10), 8),
            campaign(21, "Finie tard", date(2026, 9, 1), day(3), 8),
            campaign(22, "Demain", day(13), day(20), 8),
            campaign(23, "Plus tard", day(15), day(21), 8),
            campaign(24, "Ce soir", day(1), day(12), 8),
            campaign(25, "Encore", day(1), day(17), 8),
            suspended,
        ];
    }
    let bench = Bench::with(store, SpotStore::new());
    let page = bench.page(date(2026, 10, 12));
    let lines = page.items.with(|items| {
        let line = |item: &Rc<radio_client_presentation::programming::CampaignListItem>| {
            let group = if item.is_group_start { item.group_title.as_str() } else { "" };
            format!("{group}|{}|{}|{}", item.name(), item.status_label(), item.when_text)
        };
        items.iter().map(line).collect::<Vec<_>>()
    });
    assert_eq!(
        lines,
        [
            "EN COURS · 2|Ce soir|EN COURS|se termine ce soir",
            "|Encore|EN COURS|encore 5 jours",
            "À VENIR · 2|Demain|À VENIR|commence demain",
            "|Plus tard|À VENIR|commence dans 3 jours",
            "SUSPENDUES · 1|Arrêtée|SUSPENDUE|suspendue : aucun passage",
            "TERMINÉES · 2|Finie tard|TERMINÉE|terminée le 03/10",
            "|Finie tôt|TERMINÉE|terminée le 10/09",
        ]
    );
    assert_eq!(page.count_text(), "2 en cours · 2 à venir · 2 terminées · 1 suspendue");
    let suspended = find(&page.items, |item| item.status == CampaignStatus::Suspended);
    assert_eq!(suspended.bookings_text(), "aucun passage");
    assert!(!suspended.has_advertiser());
    let first = page.items.get(0).unwrap();
    assert_eq!(
        (first.period_text().as_str(), first.bookings_text().as_str()),
        ("du 01/10 au 12/10/2026", "1 passage/sem.")
    );
}

#[test]
fn the_report_opens_at_each_request_and_closes_with_its_campaign() {
    let bench = Bench::new();
    let page = bench.page(date(2026, 10, 12));
    run(&bench.vm.report_command);
    assert!(page.show_report.get());
    run(&page.close_report_command);
    assert!(!page.show_report.get());
    run(&bench.vm.report_command);
    assert!(page.show_report.get(), "le meme rapport se rouvre");
    run(&bench.vm.new_command);
    assert!(!page.show_report.get());

    // Rapport arrive apres le depart vers une autre campagne.
    let other = campaign(23, "Autre", date(2026, 10, 10), date(2026, 10, 31), 9);
    bench.store.state().campaigns.push(other);
    bench.reload(false, false);
    bench.select("Garage Martin");
    let gate = bench.store.hold("report");
    bench.vm.report_command.execute(&Value::Null);
    wait_until("la demande", || bench.vm.is_busy.get());
    let vm = &bench.vm;
    bench.select("Autre");
    gate.notify_one();
    wait_until("le rapport", || !vm.report_command.is_running());
    assert_eq!(bench.shown(), "Autre");
    assert_eq!(vm.report_text.get(), "", "le rapport d'une autre campagne ne s'affiche pas");
    assert!(!page.show_report.get());
}

#[test]
fn showing_the_ended_campaigns_keeps_the_edits() {
    let bench = Bench::new();
    let vm = &bench.vm;
    let gate = bench.store.hold("campaigns");
    vm.priority.set(9);
    bench.toggle(3, 8);
    // Coche, decoche, recoche : la derniere lecture fait foi, sans doublon.
    vm.show_ended.set(true);
    wait_until("la lecture", || vm.is_busy.get());
    vm.show_ended.set(false);
    vm.show_ended.set(true);
    wait_until("les campagnes terminees", || bench.names().len() == 2);
    gate.notify_one();
    settle();
    assert_eq!(bench.names(), ["Garage Martin", "Soldes (terminée)"]);
    assert_eq!((vm.priority.get(), bench.count(3, 8)), (9, 1));
    assert!(vm.is_dirty.get());
    run(&vm.save_command);
    assert_eq!(bench.store.called("savecampaign:21:Garage Martin:5"), 1);
}

#[test]
fn another_campaign_opened_during_the_save_stays_open() {
    let store = ProgrammingStore::new();
    let other = campaign(23, "Soldes d'octobre", date(2026, 10, 10), date(2026, 10, 31), 9);
    store.state().campaigns.push(other);
    let bench = Bench::with(store, SpotStore::new());
    let vm = &bench.vm;
    let (listed, _guard) = seen(&vm.listed);
    vm.priority.set(9);
    let gate = bench.store.hold("savecampaign");
    vm.save_command.execute(&Value::Null);
    wait_until("l'envoi", || vm.is_busy.get());
    bench.select("Soldes d'octobre");
    vm.notes.set("à relire");
    gate.notify_one();
    wait_until("l'enregistrement", || !vm.save_command.is_running());
    assert_eq!((bench.shown().as_str(), vm.notes.get().as_str()), ("Soldes d'octobre", "à relire"));
    assert!(vm.is_dirty.get());
    assert_eq!(find(&vm.campaigns, |c| c.id == 21).priority, 9);
    assert_eq!(listed.borrow().len(), 1);
}

#[test]
fn a_change_elsewhere_rereads_screens_spots_and_campaigns_and_keeps_the_choice() {
    let bench = Bench::new();
    {
        let mut state = bench.store.state();
        state.lists[1].code = "PUB16".to_owned();
        state.lists.push(crate::support::screen(8, "PUB45", "Écran pub H45", 45, 2, None));
        state
            .campaigns
            .insert(0, campaign(23, "Autre", date(2026, 10, 10), date(2026, 10, 31), 9));
    }
    bench
        .media
        .items
        .lock()
        .unwrap()
        .push(item(504, ItemKind::Ad, 7, "", "Spot Neuf", 10));
    bench.reload(true, true);
    assert_eq!(bench.shown(), "Garage Martin");
    assert_eq!(bench.list_id(), 7);
    let labels = bench
        .vm
        .columns
        .with(|columns| columns.iter().map(|c| c.label.clone()).collect::<Vec<_>>());
    assert_eq!((labels.len(), &labels[..2]), (14, &["PUB16".to_owned(), "PUB45".to_owned()][..]));
    assert_eq!(bench.vm.spots.len(), 4);
    assert_eq!(bench.names(), ["Autre", "Garage Martin"]);
    bench.store.state().fail_on_read.insert("lists");
    bench.reload(true, false);
    assert!(!bench.vm.has_error.get(), "les ecrans deja connus suffisent");
}

/// Les jours sont comptes, pas parcourus : une annee mal tapee ne fige pas l'ecran.
#[test]
fn a_period_of_millennia_is_counted_at_once() {
    let bench = Bench::new();
    let vm = &bench.vm;
    vm.start_date.set(DayValue(date(1, 1, 1)));
    vm.end_date.set(DayValue(date(9999, 12, 31)));
    // 521 723 lundis, 521 723 mardis.
    assert_eq!(vm.period_bookings(), 521_723 * 4);
    vm.start_date.set(DayValue(date(2026, 10, 6)));
    vm.end_date.set(DayValue(date(2026, 10, 11)));
    assert_eq!(vm.period_bookings(), 1, "du mardi au dimanche : le mardi seul");
}

#[test]
fn a_closed_editor_is_freed() {
    let bench = Bench::new();
    let page = bench.page(date(2026, 10, 12));
    let (vm, cell, weak_page) = (Rc::downgrade(&bench.vm), Rc::downgrade(&bench.cell(1, 8)), Rc::downgrade(&page));
    drop((bench, page));
    assert!(vm.upgrade().is_none());
    assert!(cell.upgrade().is_none());
    assert!(weak_page.upgrade().is_none());
}
