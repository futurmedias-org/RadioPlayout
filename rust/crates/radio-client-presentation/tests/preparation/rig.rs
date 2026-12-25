//! Un poste de demonstration ouvert sur un onglet d'edition de la Programmation, avec les vraies pages.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use radio_client_core::log_store::LogStore as _;
use radio_client_presentation::{
    abstractions::start,
    programming::{CampaignPageViewModel, GridPageViewModel, ProgrammingScreenViewModel, ProgrammingTab},
    services::{ConfirmRequest, demo_log_store::DemoLogStore},
    shell::{Screen as _, ScreenModules, shortcut_map},
    shortcuts::shortcut_catalog,
    view_models::{ClockBranchViewModel, ClockEditorViewModel, ClockSlotViewModel, RulesEditorViewModel, SequenceEditorViewModel},
};
use radio_contracts::{ClockDto, ClockSlotKind, MusicTemplateDto};
use radio_ui::{
    model::{Bindable, Command, Data, ToValue},
    value::Value,
};

use super::support::run_with;
use crate::harness::{DemoPost, PostOptions, settle, wait, wait_until};

pub struct Rig {
    pub post: DemoPost,
    pub prog: Rc<ProgrammingScreenViewModel>,
    pub demo: Arc<DemoLogStore>,
    pub grid: Rc<GridPageViewModel>,
    pub clocks: Rc<ClockEditorViewModel>,
    pub sequences: Rc<SequenceEditorViewModel>,
    pub rules: Rc<RulesEditorViewModel>,
    pub campaigns: Rc<CampaignPageViewModel>,
}

fn typed<T: Bindable + 'static>(page: Option<Data>) -> Rc<T> {
    page.and_then(|data| data.downcast::<T>()).expect("la page de cet onglet")
}

impl Rig {
    pub fn open(tab: ProgrammingTab) -> Self {
        Self::with(tab, |_| ())
    }

    /// `setup` regle le LOG de la demonstration avant que l'onglet ne le lise.
    pub fn with(tab: ProgrammingTab, setup: impl FnOnce(&Arc<DemoLogStore>)) -> Self {
        let demo = Rc::new(RefCell::new(None));
        let receive = demo.clone();
        let post = DemoPost::open(PostOptions {
            log: Some(Rc::new(move |log: &Arc<DemoLogStore>| {
                receive.replace(Some(log.clone()));
            })),
            screens: ScreenModules::default().with("programmation", ProgrammingScreenViewModel::new),
            ..PostOptions::default()
        });
        let demo = demo.take().unwrap();
        setup(&demo);
        let prog: Rc<ProgrammingScreenViewModel> = post.shell.screen("programmation").unwrap();
        let rig = Self {
            grid: typed(prog.grid_page()),
            clocks: typed(prog.clocks()),
            sequences: typed(prog.sequences()),
            rules: typed(prog.rules()),
            campaigns: typed(prog.campaign_page()),
            post,
            prog,
            demo,
        };
        rig.post.shell.navigate("programmation");
        rig.show(tab);
        rig
    }

    /// WEEKEND : jingle, condition, remplissage.
    pub fn weekend() -> Self {
        let rig = Self::open(ProgrammingTab::Clocks);
        rig.open_clock(4);
        rig
    }

    pub fn open_clock(&self, id: i32) {
        self.clocks.select_clock(id);
        self.rest();
    }

    fn is_busy(&self) -> bool {
        self.prog.log.is_busy.get()
            || self.grid.grid.is_busy.get()
            || self.clocks.is_busy.get()
            || self.sequences.is_busy.get()
            || self.rules.is_busy.get()
            || self.campaigns.campaign.is_busy.get()
    }

    /// Les lectures et les enregistrements en cours sont finis. Une question affichee les retient : ne pas l'appeler a ce moment.
    #[track_caller]
    pub fn rest(&self) {
        for _ in 0..2 {
            self.post.tick(2);
            settle();
            wait_until("la fin d'une lecture", || !self.is_busy());
        }
        self.post.tick(1);
    }

    #[track_caller]
    pub fn show(&self, tab: ProgrammingTab) {
        self.prog.selected_tab.set(tab);
        self.rest();
    }

    pub fn is_unsaved(&self, tab: ProgrammingTab) -> bool {
        self.prog.tab(tab).unwrap().has_unsaved()
    }

    pub fn badge(&self) -> String {
        self.prog.base().badge.get()
    }

    /// Fait l'action jusqu'au bout.
    #[track_caller]
    pub fn run(&self, command: &Command) {
        self.run_with(command, Value::Null);
    }

    #[track_caller]
    pub fn run_with(&self, command: &Command, parameter: impl ToValue) {
        assert!(run_with(command, parameter), "action grisée");
        self.rest();
    }

    /// Fait l'action, qui pose une question.
    #[track_caller]
    pub fn ask(&self, command: &Command, parameter: impl ToValue) -> ConfirmRequest {
        assert!(command.execute(&parameter.to_value()), "action grisée");
        self.question()
    }

    #[track_caller]
    pub fn question(&self) -> ConfirmRequest {
        wait_until("une question", || self.has_question());
        self.post.dialogs.current.get().unwrap().request.clone()
    }

    pub fn has_question(&self) -> bool {
        self.post.dialogs.current.get().is_some()
    }

    #[track_caller]
    pub fn answer(&self, confirm: bool) {
        self.post.answer(confirm);
        self.rest();
    }

    /// Une touche dans la fenetre : l'ecran d'abord, puis les raccourcis globaux.
    #[track_caller]
    pub fn press(&self, gesture: &str) {
        self.type_key(gesture, false);
    }

    /// La meme, le clavier dans un champ.
    #[track_caller]
    pub fn type_key(&self, gesture: &str, in_text_input: bool) {
        let chord = shortcut_catalog::parse_keys(gesture).unwrap();
        let screen = self.post.shell.current_screen().unwrap();
        if !screen.handle_key(&chord, in_text_input) {
            let shortcuts = self.post.shell.shortcuts();
            if let Some(binding) = shortcut_map::find(&shortcuts, &chord)
                && binding.is_global
            {
                binding.execute();
            }
        }
        self.rest();
    }

    /// Ferme la fenetre : une saisie refusee la garde ouverte, la question a sa reponse. Rend si elle s'est fermee, et ce qui a ete demande.
    #[track_caller]
    pub fn close_window(&self, answer: bool) -> (bool, Option<ConfirmRequest>) {
        if self.post.shell.apply_pending_input().is_some() {
            return (false, None);
        }
        if !self.post.shell.needs_close_confirmation() {
            return (true, None);
        }
        let closed = Rc::new(RefCell::new(None));
        let (store, closing) = (closed.clone(), self.post.shell.confirm_close());
        start(async move {
            let answer = closing.await;
            store.replace(Some(answer));
        });
        wait_until("la reponse de la fermeture", || closed.borrow().is_some() || self.has_question());
        let asked = self.has_question().then(|| self.question());
        if asked.is_some() {
            self.answer(answer);
        }
        wait_until("la fermeture", || closed.borrow().is_some());
        (closed.take().unwrap(), asked)
    }

    /// Médiathèque… puis retour, comme un animateur : ici, l'Antenne.
    pub fn round_trip(&self) {
        self.post.shell.navigate("antenne");
        self.rest();
        self.post.shell.navigate("programmation");
        self.rest();
    }

    // ---- ce que le serveur a

    pub fn stored_clock(&self, id: i32) -> ClockDto {
        let demo = self.demo.clone();
        let clocks = wait(async move { demo.get_clocks(1).await }).unwrap();
        clocks.into_iter().find(|clock| clock.id == id).unwrap()
    }

    pub fn save_clock(&self, clock: ClockDto) {
        let demo = self.demo.clone();
        wait(async move { demo.save_clock(&clock).await }).unwrap();
    }

    pub fn templates(&self) -> Vec<MusicTemplateDto> {
        let demo = self.demo.clone();
        wait(async move { demo.get_templates(1).await }).unwrap()
    }

    pub fn stored_sequence(&self, code: &str) -> MusicTemplateDto {
        self.templates().into_iter().find(|template| template.code == code).unwrap()
    }

    // ---- horloges

    pub fn slot(&self, index: usize) -> Rc<ClockSlotViewModel> {
        self.clocks.slots.get(index).unwrap()
    }

    #[track_caller]
    pub fn slot_of(&self, kind: ClockSlotKind) -> Rc<ClockSlotViewModel> {
        super::support::find(&self.clocks.slots, |slot| slot.kind.get() == kind)
    }

    /// Le creneau Condition de WEEKEND, choisi.
    #[track_caller]
    pub fn condition(&self) -> Rc<ClockSlotViewModel> {
        let slot = self.slot_of(ClockSlotKind::Condition);
        self.clocks.set_selected_slot(Some(slot.clone()));
        slot
    }

    /// Tape dans un champ du volet sans en sortir : la saisie attend. Le champ s'applique par `apply`, comme le fait la vue, qui rend la raison d'un refus.
    pub fn type_and_stay(&self, apply: impl Fn() -> Option<String> + 'static) {
        self.clocks.set_pending_input_committer(Some(Rc::new(apply)));
        self.clocks.has_pending_input.set(true);
    }

    /// Sort du champ : la saisie s'applique, un refus se dit aussi dans la ligne d'etat.
    #[track_caller]
    pub fn leave_field(&self) {
        if let Some(refusal) = self.clocks.apply_pending_input() {
            self.clocks.report_input_refusal(&refusal);
        }
        self.rest();
    }
}

/// Champ « de » d'un cas.
pub fn from_field(case: &Rc<ClockBranchViewModel>, text: &'static str) -> impl Fn() -> Option<String> + use<> {
    let case = Rc::downgrade(case);
    move || {
        let case = case.upgrade()?;
        case.set_from_text(text.to_owned());
        Some(case.input_problem.get()).filter(|problem| !problem.is_empty())
    }
}
