//! Onglets RÈGLES et CAMPAGNES du poste.

use radio_client_presentation::{
    programming::{CampaignStatus, ProgrammingTab},
    view_models::RulesPreset,
};

use crate::{
    rig::Rig,
    support::{can, find, run, run_with},
};

#[test]
fn rules_presets_and_category_overrides_are_saved() {
    let rig = Rig::open(ProgrammingTab::Rules);
    let rules = &rig.rules;
    assert!(rules.loaded.get());
    run_with(&rules.apply_preset_command, "Balanced".to_owned());
    assert!(rules.is_balanced());
    assert_eq!((rules.preset(), rules.max_penalty.get()), (RulesPreset::Balanced, 40));
    let hit = find(&rules.categories, |category| category.code() == "HIT");
    hit.artist.set("90");
    assert!(hit.has_override());
    assert!(
        !hit.inherited_title().is_empty(),
        "la valeur de la station s'ecrit en gris dans le champ vide"
    );
    assert_eq!(rig.prog.unsaved_text(), "Non enregistré : les règles");
    rig.press("Ctrl+S");
    assert!(!rules.is_dirty.get(), "{}", rules.status.get());
    assert!(
        rules.override_text().contains("catégories avec surcharge"),
        "{}",
        rules.override_text()
    );
}

#[test]
fn closing_the_window_with_unsaved_rules_asks_and_comes_back_to_them() {
    let rig = Rig::open(ProgrammingTab::Rules);
    rig.rules.artist_separation_min.set(rig.rules.artist_separation_min.get() + 5);
    rig.show(ProgrammingTab::Grid);
    rig.post.shell.navigate("antenne");
    assert_eq!(rig.badge(), "●");
    let (closed, asked) = rig.close_window(false);
    assert!(!closed);
    let asked = asked.unwrap();
    assert!(asked.detail.starts_with("Non enregistré : les règles"), "{}", asked.detail);
    assert_eq!(asked.safe_choice, "Continuer l'édition");
    assert_eq!(rig.post.shell.current_screen().unwrap().base().key, "programmation");
    assert_eq!(rig.prog.selected_tab.get(), ProgrammingTab::Rules);
}

#[test]
fn campaigns_are_listed_by_state_and_cells_book() {
    let rig = Rig::open(ProgrammingTab::Campaigns);
    let (page, campaign) = (&rig.campaigns, &rig.campaigns.campaign);
    let items = page.items.to_vec();
    let place = |label| items.iter().position(|item| item.status_label() == label).unwrap();
    assert!(place("EN COURS") < place("À VENIR"));
    let mut groups = items.iter().filter(|item| item.is_group_start);
    assert!(groups.any(|item| item.group_title.starts_with("EN COURS")));
    assert_eq!(page.selected_item().unwrap().status, CampaignStatus::Running);

    let weekly = campaign.weekly_bookings();
    let cell = campaign
        .all_cells()
        .into_iter()
        .find(|cell| !cell.is_booked() && cell.hour == 3)
        .unwrap();
    run_with(&campaign.toggle_cell_command, cell.clone());
    assert!(cell.is_booked(), "un clic reserve la case");
    run_with(&campaign.add_pass_command, cell.clone());
    assert_eq!(cell.count.get(), 2, "Maj+clic : un passage de plus");
    assert_eq!(campaign.weekly_bookings(), weekly + 2);
    assert!(rig.prog.unsaved_text().starts_with("Non enregistré : la campagne « "));

    rig.run(&campaign.report_command);
    assert!(page.show_report.get(), "le rapport s'ouvre dans un volet");
    rig.press("Escape");
    assert!(!page.show_report.get());
    run(&campaign.revert_command);
    assert_eq!(campaign.weekly_bookings(), weekly);
}

#[test]
fn campaign_delete_names_the_campaign_and_duplicate_keeps_the_bookings() {
    let rig = Rig::open(ProgrammingTab::Campaigns);
    let (page, campaign) = (&rig.campaigns, &rig.campaigns.campaign);
    let copy = format!("{} (copie)", campaign.name.get());
    let weekly = campaign.weekly_bookings();
    rig.run(&campaign.duplicate_command);
    assert!(campaign.is_new.get());
    assert_eq!((campaign.name.get(), campaign.weekly_bookings()), (copy.clone(), weekly));
    // Comme en C#, la copie ne s'enregistre qu'une fois touchee.
    assert!(!can(&campaign.save_command));
    campaign.notes.set("copie");
    rig.run(&campaign.save_command);
    let is_listed = || page.items.with(|items| items.iter().any(|item| item.name() == copy));
    assert!(is_listed());
    let asked = rig.ask(&campaign.delete_command, radio_ui::value::Value::Null);
    assert_eq!(asked.question, format!("Supprimer la campagne « {copy} » ?"));
    assert_eq!(asked.verb, "Supprimer la campagne");
    rig.answer(true);
    assert!(!is_listed());
}
