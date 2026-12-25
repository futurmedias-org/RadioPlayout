//! Point d'enregistrement des onglets d'edition : Grille, Horloges, Séquences, Règles et Campagnes, et ce qu'un onglet change aux autres.

use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

use radio_contracts::{sync::sync_domains, text};
use radio_ui::model::{Command, Data, ToValue};

use super::{CampaignPageViewModel, GridPageViewModel, PageKey, PageSite, ProgrammingPage, ProgrammingTab, press};
use crate::{
    abstractions::{Answer, start},
    local_time::in_zone,
    services::Domains,
    view_models::{
        CampaignEditorViewModel, ClockEditorViewModel, GridEditorViewModel, RulesEditorViewModel, SequenceEditorViewModel,
        sequence_editor_view_model::{unsaved_clock_cites, unsaved_grid_cites},
    },
};

/// Pages d'un compte qui programme, reliees entre elles.
pub type Pages = Vec<(ProgrammingTab, Rc<dyn ProgrammingPage>)>;

/// Une page arrive en ajoutant ici sa construction. `LOG` et `VOICE TRACK` appartiennent a l'ecran.
pub fn create(site: &PageSite) -> Pages {
    let editors = Editors::new(site);
    let (utc_now, zone) = (site.utc_now.clone(), site.zone);
    let today = move || in_zone(utc_now(), zone).date();
    vec![
        (
            ProgrammingTab::Grid,
            Rc::new(GridPage {
                view: GridPageViewModel::new(editors.grid.clone()),
                editors: editors.clone(),
            }),
        ),
        (ProgrammingTab::Clocks, Rc::new(ClocksPage(editors.clone()))),
        (ProgrammingTab::Sequences, Rc::new(SequencesPage(editors.clone()))),
        (
            ProgrammingTab::Rules,
            Rc::new(RulesPage {
                rules: RulesEditorViewModel::new(site.session.log.clone(), site.dialogs.clone(), site.session.station_id),
                is_open: Cell::default(),
            }),
        ),
        (
            ProgrammingTab::Campaigns,
            Rc::new(CampaignsPage {
                view: CampaignPageViewModel::new(
                    CampaignEditorViewModel::new(
                        site.session.log.clone(),
                        site.dialogs.clone(),
                        site.session.station_id,
                        Some(site.session.media.clone()),
                        site.zone,
                    ),
                    today,
                ),
                is_open: Cell::default(),
            }),
        ),
    ]
}

/// Les trois editeurs qui dependent les uns des autres. Un onglet jamais ouvert n'a rien a relire : sa premiere ouverture lira le serveur.
struct Editors {
    this: Weak<Self>,
    grid: Rc<GridEditorViewModel>,
    clocks: Rc<ClockEditorViewModel>,
    sequences: Rc<SequenceEditorViewModel>,
    grid_open: Cell<bool>,
    clocks_open: Cell<bool>,
    sequences_open: Cell<bool>,
    select_tab: Rc<dyn Fn(ProgrammingTab)>,
}

impl Editors {
    fn new(site: &PageSite) -> Rc<Self> {
        let (store, dialogs, station) = (&site.session.log, &site.dialogs, site.session.station_id);
        let editors = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            grid: GridEditorViewModel::new(store.clone(), dialogs.clone(), station),
            clocks: ClockEditorViewModel::new(store.clone(), dialogs.clone(), station, Some(site.session.media.clone())),
            sequences: SequenceEditorViewModel::new(store.clone(), dialogs.clone(), station),
            grid_open: Cell::default(),
            clocks_open: Cell::default(),
            sequences_open: Cell::default(),
            select_tab: site.select_tab.clone(),
        });
        editors.connect();
        editors
    }

    fn connect(&self) {
        let this = &self.this;
        self.sequences.saved.on(this, |editors, _| editors.refresh_grid_sequences());
        // Une horloge modifiee garde ses modifications : seules ses listes de choix sont relues, un creneau qui cite la sequence supprimee le dit.
        self.sequences.deleted.on(this, |editors, _| {
            editors.refresh_grid_sequences();
            if editors.clocks_open.get() {
                let clocks = editors.clocks.clone();
                start(async move {
                    if clocks.is_dirty.get() || clocks.has_pending_input.get() {
                        clocks.refresh_sequences().await;
                    } else {
                        clocks.reload_from_server().await;
                    }
                });
            }
        });
        self.grid.written.on(this, |editors, ()| editors.refresh_usage());
        self.clocks.saved.on(this, |editors, _| editors.on_clocks_changed());
        self.clocks.deleted.on(this, |editors, _| editors.on_clocks_changed());
        self.grid.edit_clock_requested.on(this, |editors, clock_id| {
            let (clocks, clock_id) = (editors.clocks.clone(), *clock_id);
            editors.clocks_open.set(true);
            (editors.select_tab)(ProgrammingTab::Clocks);
            start(async move { clocks.open(clock_id).await });
        });
        self.clocks
            .grid_requested
            .on(this, |editors, ()| (editors.select_tab)(ProgrammingTab::Grid));
        // « Supprimer… » reste grise tant qu'une horloge ou une case modifiee ici cite la sequence.
        let of = this.clone();
        self.sequences
            .set_unsaved_uses(move |id| of.upgrade().map_or_else(Vec::new, |editors| editors.unsaved_uses(id)));
        self.clocks
            .is_dirty
            .changed(this, |editors, _| editors.sequences.refresh_delete_state());
        self.grid
            .dirty_count
            .changed(this, |editors, _| editors.sequences.refresh_delete_state());
    }

    fn refresh_grid_sequences(&self) {
        if self.grid_open.get() {
            let grid = self.grid.clone();
            start(async move { grid.refresh_sequences().await });
        }
    }

    fn refresh_usage(&self) {
        if self.sequences_open.get() {
            let sequences = self.sequences.clone();
            start(async move { sequences.refresh_usage().await });
        }
    }

    fn on_clocks_changed(&self) {
        if self.grid_open.get() {
            let grid = self.grid.clone();
            start(async move { grid.refresh_clocks().await });
        }
        self.refresh_usage();
    }

    /// Ce que les horloges et la grille de ce poste font d'une sequence sans l'avoir enregistre.
    fn unsaved_uses(&self, sequence_id: i32) -> Vec<String> {
        let mut reasons = Vec::new();
        if self.clocks_open.get() && self.clocks.is_dirty.get() && self.clocks.cites_sequence(sequence_id) {
            let code = self.clocks.code.get();
            reasons.push(unsaved_clock_cites((!self.clocks.is_new.get()).then_some(code.as_str())));
        }
        if self.grid_open.get() {
            match self.grid.unsaved_cells_with(sequence_id) {
                0 => {}
                cells => reasons.push(unsaved_grid_cites(cells)),
            }
        }
        reasons
    }
}

/// Fait l'action d'une touche sur un element. La touche est prise meme si elle est grisee.
fn press_with(command: &Command, parameter: &impl ToValue) -> bool {
    command.execute(&parameter.to_value());
    true
}

struct GridPage {
    view: Rc<GridPageViewModel>,
    editors: Rc<Editors>,
}

impl ProgrammingPage for GridPage {
    fn data(&self) -> Data {
        Data::new(self.view.clone())
    }

    fn shown(&self) {
        if !self.editors.grid_open.replace(true) {
            let grid = self.editors.grid.clone();
            start(async move { grid.load().await });
        }
    }

    fn is_loaded(&self) -> bool {
        self.editors.grid_open.get()
    }

    fn unsaved_part(&self) -> Option<String> {
        match self.editors.grid.dirty_count.get() {
            0 => None,
            1 => Some("la grille (1 case)".to_owned()),
            count => Some(format!("la grille ({count} cases)")),
        }
    }

    fn reload(&self, domains: &Domains) -> Answer<()> {
        let (grid, lists) = (self.editors.grid.clone(), domains.contains(sync_domains::LISTS));
        Box::pin(async move { grid.reload_from_server(lists).await })
    }

    fn discard_edits(&self) {
        self.editors.grid.discard_edits();
    }

    fn handle_key(&self, key: &PageKey<'_>) -> bool {
        let grid = &self.editors.grid;
        match key.name {
            "S" if key.is_control() => press(&grid.save_command),
            _ if key.in_text_input => false,
            "Up" | "Down" | "Left" | "Right" if key.is_plain() || key.is_shift() => {
                let command = if key.is_shift() {
                    &grid.extend_cursor_command
                } else {
                    &grid.move_cursor_command
                };
                press_with(command, &key.name.to_lowercase())
            }
            "Return" if key.is_plain() => press(&grid.assign_command),
            "Delete" if key.is_plain() => press(&grid.clear_cells_command),
            "Escape" if key.is_plain() => press(&grid.clear_selection_command),
            "A" if key.is_control() => press(&grid.select_all_command),
            "C" if key.is_control() => press(&grid.copy_cursor_day_command),
            "V" if key.is_control() => press(&grid.paste_cursor_day_command),
            "B" if key.is_control() => press(&grid.toggle_paint_mode_command),
            // Rien ne joue dans une liste.
            "Space" => key.is_plain(),
            _ => false,
        }
    }
}

struct ClocksPage(Rc<Editors>);

impl ProgrammingPage for ClocksPage {
    fn data(&self) -> Data {
        Data::new(self.0.clocks.clone())
    }

    fn shown(&self) {
        if !self.0.clocks_open.replace(true) {
            let clocks = self.0.clocks.clone();
            start(async move { clocks.load().await });
        }
    }

    fn is_loaded(&self) -> bool {
        self.0.clocks_open.get()
    }

    fn unsaved_part(&self) -> Option<String> {
        let clocks = &self.0.clocks;
        // Une heure tapee, pas encore appliquee, compte : une relecture l'effacerait.
        let (is_dirty, has_input) = (clocks.is_dirty.get(), clocks.has_pending_input.get());
        named(
            is_dirty || has_input,
            clocks.is_new.get(),
            &clocks.code.get(),
            "une nouvelle horloge",
            |code| format!("l'horloge {}", text::upper(code)),
        )
    }

    fn reload(&self, _domains: &Domains) -> Answer<()> {
        let clocks = self.0.clocks.clone();
        Box::pin(async move { clocks.reload_from_server().await })
    }

    fn handle_key(&self, key: &PageKey<'_>) -> bool {
        let clocks = &self.0.clocks;
        match key.name {
            "S" if key.is_control() => press(&clocks.save_command),
            "F2" if key.is_plain() => press(&clocks.rename_command),
            _ if key.in_text_input => false,
            "Insert" if key.is_plain() => press(&clocks.insert_slot_command),
            "D" if key.is_control() => press(&clocks.duplicate_slot_command),
            "Delete" if key.is_plain() => press(&clocks.remove_slot_command),
            "Up" if key.is_control() => press(&clocks.move_slot_up_command),
            "Down" if key.is_control() => press(&clocks.move_slot_down_command),
            "Return" if key.is_plain() => {
                clocks.focus_slot_editor_requested.raise(&());
                true
            }
            "Space" => key.is_plain(),
            _ => false,
        }
    }

    /// Un refus se lit aussi dans l'onglet : le poste reste ouvert dessus.
    fn apply_pending_input(&self) -> Option<String> {
        let clocks = &self.0.clocks;
        clocks.apply_pending_input().inspect(|refusal| clocks.report_input_refusal(refusal))
    }
}

struct SequencesPage(Rc<Editors>);

impl ProgrammingPage for SequencesPage {
    fn data(&self) -> Data {
        Data::new(self.0.sequences.clone())
    }

    fn shown(&self) {
        let sequences = self.0.sequences.clone();
        // Un creneau ou une case changes entre-temps, sans enregistrer, comptent pour « Supprimer… ».
        sequences.refresh_delete_state();
        if !self.0.sequences_open.replace(true) {
            start(async move { sequences.load().await });
        }
    }

    fn is_loaded(&self) -> bool {
        self.0.sequences_open.get()
    }

    fn unsaved_part(&self) -> Option<String> {
        let sequences = &self.0.sequences;
        let (is_dirty, is_new) = (sequences.is_dirty.get(), sequences.is_new.get());
        named(is_dirty, is_new, &sequences.code.get(), "une nouvelle séquence", |code| {
            format!("la séquence {}", text::upper(code))
        })
    }

    fn reload(&self, _domains: &Domains) -> Answer<()> {
        let sequences = self.0.sequences.clone();
        Box::pin(async move { sequences.load().await })
    }

    fn discard_edits(&self) {
        self.0.sequences.discard_edits();
    }

    fn handle_key(&self, key: &PageKey<'_>) -> bool {
        let sequences = &self.0.sequences;
        if key.name == "S" && key.is_control() {
            return press(&sequences.save_command);
        }
        // Un arbre de categories garde ses touches.
        if key.in_text_input || sequences.picker_has_focus.get() {
            return false;
        }
        let current = sequences.current_slot();
        match (key.name, current) {
            // Apres la categorie choisie ; a defaut, en fin du premier bloc.
            ("Insert", Some(slot)) if key.is_plain() => press_with(&sequences.open_add_after_command, &Some(slot)),
            ("Insert", None) if key.is_plain() => press_with(&sequences.open_add_command, &sequences.blocks.get(0)),
            ("Up", Some(slot)) if key.is_control() => press_with(&sequences.move_slot_up_command, &Some(slot)),
            ("Down", Some(slot)) if key.is_control() => press_with(&sequences.move_slot_down_command, &Some(slot)),
            ("Delete", Some(slot)) if key.is_plain() => {
                press_with(&sequences.remove_slot_command, &Some(slot));
                sequences.set_current_slot(None);
                true
            }
            _ => false,
        }
    }
}

struct RulesPage {
    rules: Rc<RulesEditorViewModel>,
    is_open: Cell<bool>,
}

impl RulesPage {
    fn load(&self) -> Answer<()> {
        let rules = self.rules.clone();
        Box::pin(async move { rules.load().await })
    }
}

impl ProgrammingPage for RulesPage {
    fn data(&self) -> Data {
        Data::new(self.rules.clone())
    }

    fn shown(&self) {
        if !self.is_open.replace(true) {
            start(self.load());
        }
    }

    fn is_loaded(&self) -> bool {
        self.is_open.get()
    }

    fn unsaved_part(&self) -> Option<String> {
        self.rules.is_dirty.get().then(|| "les règles".to_owned())
    }

    fn reload(&self, _domains: &Domains) -> Answer<()> {
        self.load()
    }

    fn handle_key(&self, key: &PageKey<'_>) -> bool {
        key.name == "S" && key.is_control() && press(&self.rules.save_command)
    }
}

struct CampaignsPage {
    view: Rc<CampaignPageViewModel>,
    is_open: Cell<bool>,
}

impl ProgrammingPage for CampaignsPage {
    fn data(&self) -> Data {
        Data::new(self.view.clone())
    }

    fn shown(&self) {
        if !self.is_open.replace(true) {
            let campaign = self.view.campaign.clone();
            start(async move { campaign.load().await });
        }
    }

    fn is_loaded(&self) -> bool {
        self.is_open.get()
    }

    fn unsaved_part(&self) -> Option<String> {
        let campaign = &self.view.campaign;
        let (is_dirty, is_new) = (campaign.is_dirty.get(), campaign.is_new.get());
        named(is_dirty, is_new, &campaign.name.get(), "une nouvelle campagne", |name| {
            format!("la campagne « {name} »")
        })
    }

    fn reload(&self, domains: &Domains) -> Answer<()> {
        let campaign = self.view.campaign.clone();
        let (lists, spots) = (domains.contains(sync_domains::LISTS), domains.contains(sync_domains::MEDIA));
        Box::pin(async move { campaign.reload_from_server(lists, spots).await })
    }

    fn handle_key(&self, key: &PageKey<'_>) -> bool {
        match key.name {
            "S" if key.is_control() => press(&self.view.campaign.save_command),
            "Escape" if key.is_plain() && !key.in_text_input && self.view.show_report.get() => press(&self.view.close_report_command),
            _ => false,
        }
    }
}

/// Ce qu'un onglet garde, par le nom de son element ; sans nom, c'est un nouveau.
fn named(is_dirty: bool, is_new: bool, name: &str, new: &str, known: impl Fn(&str) -> String) -> Option<String> {
    let name = name.trim();
    is_dirty.then(|| if is_new || name.is_empty() { new.to_owned() } else { known(name) })
}
