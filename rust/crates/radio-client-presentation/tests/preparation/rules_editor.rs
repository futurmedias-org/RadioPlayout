//! Onglet RÈGLES : regles de la station, couts, surcharges par categorie, validation, enregistrement.

use std::{rc::Rc, sync::Arc};

use radio_client_core::Error;
use radio_client_presentation::{
    services::{ConfirmRequest, StubDialogService},
    view_models::{CategoryRuleRowViewModel, RulesEditorViewModel, RulesPreset},
};
use radio_contracts::CategoryRuleDto;
use radio_ui::value::Value;

use crate::{
    harness::{wait, wait_until},
    support::{ProgrammingStore, can, dialogs, find, run, run_with},
};

struct Bench {
    vm: Rc<RulesEditorViewModel>,
    store: Arc<ProgrammingStore>,
    dialogs: Rc<StubDialogService>,
}

impl Bench {
    fn new() -> Self {
        let (store, dialogs) = (ProgrammingStore::new(), dialogs());
        let vm = RulesEditorViewModel::new(store.clone(), dialogs.clone(), 1);
        let loading = vm.clone();
        wait(async move { loading.load().await });
        Self { vm, store, dialogs }
    }

    fn row(&self, code: &str) -> Rc<CategoryRuleRowViewModel> {
        find(&self.vm.categories, |row| row.code() == code)
    }

    /// Ecart accepte, puis couts : fichier, titre, artiste, album, deux lents.
    fn costs(&self) -> [i32; 6] {
        let vm = &self.vm;
        [
            &vm.max_penalty,
            &vm.track_penalty,
            &vm.title_penalty,
            &vm.artist_penalty,
            &vm.album_penalty,
            &vm.energy_penalty,
        ]
        .map(|value| value.get())
    }

    fn status(&self) -> String {
        self.vm.status.get()
    }
}

#[test]
fn load_shows_station_rules_penalty_defaults_and_category_overrides() {
    let bench = Bench::new();
    let vm = &bench.vm;
    assert!(vm.loaded.get());
    let separations = [
        &vm.artist_separation_min,
        &vm.title_separation_min,
        &vm.track_separation_min,
        &vm.album_separation_min,
    ];
    assert_eq!(separations.map(|value| value.get()), [60, 180, 180, 30]);
    assert_eq!(bench.costs(), [0, 100, 80, 50, 20, 10]);
    assert!(vm.budget_text().starts_with("Règles dures"));
    let codes = vm
        .categories
        .with(|rows| rows.iter().map(|row| row.code().to_owned()).collect::<Vec<_>>());
    assert_eq!(codes, ["ALBUM", "GOLD", "HIT", "JINGLE"], "musique d'abord");
    let jingle = bench.row("JINGLE");
    assert!(jingle.has_override());
    let texts = [
        &jingle.title,
        &jingle.artist,
        &jingle.track,
        &jingle.album,
        &jingle.max_per_hour,
        &jingle.max_penalty,
    ];
    assert_eq!(texts.map(|text| text.get()), ["0", "0", "0", "", "", ""]);
    assert_eq!(jingle.kind_label(), "jingle");
    assert!(!bench.row("HIT").has_override());
    assert_eq!(vm.override_text(), "1 catégorie avec surcharge");
    assert_eq!(bench.status(), "Règles chargées : 4 catégories, 1 catégorie avec surcharge");
    assert!(!vm.is_dirty.get());
    assert!(!can(&vm.save_command));
}

#[test]
fn edits_are_validated_and_saved_station_rules_then_dirty_overrides_only() {
    let bench = Bench::new();
    let (vm, store) = (&bench.vm, &bench.store);
    vm.max_penalty.set(25);
    assert!(vm.budget_text().starts_with("Écart accepté 25"));
    vm.track_separation_min.set(300);
    assert!(vm.is_dirty.get());
    let gold = bench.row("GOLD");
    gold.track.set("300");
    assert!(gold.is_dirty.get());
    assert_eq!(vm.override_text(), "2 catégories avec surcharge");
    let hit = bench.row("HIT");
    hit.max_per_hour.set("abc");
    run(&vm.save_command);
    assert!(vm.has_error.get());
    assert!(bench.status().contains("HIT") && bench.status().contains("max/heure"));
    assert!(hit.error.get().contains("entier positif"));
    assert_eq!(store.called("saverules"), 0, "rien n'est ecrit tant qu'une ligne est en erreur");
    hit.max_per_hour.set("");
    assert_eq!(hit.error.get(), "", "corriger le champ efface le message");

    run(&vm.save_command);
    assert!(!vm.has_error.get(), "{}", bench.status());
    {
        let state = store.state();
        assert_eq!((state.rules.max_penalty, state.rules.track_separation_min), (25, 300));
        assert_eq!(state.rules.artist_penalty, 50, "les autres valeurs sont conservees");
        let expected = CategoryRuleDto {
            category_id: 2,
            track_separation_min: Some(300),
            ..CategoryRuleDto::default()
        };
        assert_eq!(state.category_rules[&2], expected);
    }
    assert_eq!(store.called("savecatrule:2:300"), 1);
    assert_eq!(store.called("savecatrule:3"), 0, "la surcharge des jingles n'a pas bouge");
    assert_eq!(
        store.called("savecatrule:1:empty"),
        1,
        "touchee puis videe : ecrite comme vide, donc retiree"
    );
    assert_eq!(
        bench.status(),
        "Règles enregistrées (2 surcharges écrites) : elles s'appliquent aux prochaines générations"
    );
    assert!(!vm.is_dirty.get());
    assert!(!gold.is_dirty.get());

    // Vider une surcharge la retire.
    let jingle = bench.row("JINGLE");
    for field in [&jingle.title, &jingle.artist, &jingle.track] {
        field.set("");
    }
    assert!(!jingle.has_override());
    run(&vm.save_command);
    assert!(!store.state().category_rules.contains_key(&3));
    assert_eq!(store.called("savecatrule:3:empty"), 1);
    assert_eq!(vm.override_text(), "1 catégorie avec surcharge");

    // Fenetre de tirage hors bornes : refusee avant tout appel.
    vm.random_window_percent.set(0);
    let before = store.calls().len();
    run(&vm.save_command);
    assert!(vm.has_error.get());
    assert!(bench.status().contains("fenêtre"));
    assert_eq!(store.calls().len(), before);
}

#[test]
fn presets_set_the_accepted_gap_and_default_costs_and_revert_asks_with_a_verb() {
    let bench = Bench::new();
    let vm = &bench.vm;
    assert_eq!(vm.preset(), RulesPreset::Strict, "budget 0 et couts par defaut");
    assert!(vm.is_strict());
    assert_eq!(vm.preset_text(), "Réglage actuel : Strict.");
    run_with(&vm.apply_preset_command, "Balanced");
    assert_eq!(bench.costs(), [40, 100, 80, 50, 20, 10]);
    assert!(vm.is_balanced());
    assert_eq!(vm.artist_separation_min.get(), 60, "un prereglage ne change pas les separations");
    assert!(vm.budget_text().contains("Écart accepté 40"));
    assert!(vm.is_dirty.get());
    vm.title_penalty.set(70);
    assert_eq!(vm.preset(), RulesPreset::Custom);
    assert!(vm.preset_text().contains("personnalisé"));
    run_with(&vm.apply_preset_command, "Flexible");
    assert_eq!((vm.max_penalty.get(), vm.title_penalty.get()), (100, 80));
    vm.artist_separation_min.set(120);
    assert_eq!(
        bench.row("HIT").inherited_artist(),
        "120",
        "le champ vide montre la valeur de la station"
    );
    assert_eq!(bench.row("HIT").inherited_max_per_hour(), "—", "pas de plafond a la station");

    bench.dialogs.answer.set(false);
    run(&vm.revert_command);
    assert_eq!(vm.artist_separation_min.get(), 120, "annulation refusee");
    let expected = ConfirmRequest::destructive(
        "Abandonner les modifications des règles ?",
        "Les règles enregistrées sont rechargées.",
        "Abandonner les modifications",
    )
    .or_else("Continuer l'édition");
    assert_eq!(bench.dialogs.confirmations.borrow().last(), Some(&expected));
    bench.dialogs.answer.set(true);
    run(&vm.revert_command);
    assert_eq!(vm.artist_separation_min.get(), 60);
    assert!(!vm.is_dirty.get());
    assert_eq!(bench.status(), "Modifications abandonnées");

    vm.artist_separation_min.set(90);
    bench.store.state().fail_on_save = Some(Error::InvalidOperation("base injoignable".to_owned()));
    run(&vm.save_command);
    assert!(vm.has_error.get());
    assert!(bench.status().contains("injoignable"));
    assert!(vm.is_dirty.get());
    assert_eq!(vm.artist_separation_min.get(), 90, "les modifications restent");
}

#[test]
fn what_changes_during_the_save_stays_to_be_saved() {
    let bench = Bench::new();
    let vm = &bench.vm;
    let gate = bench.store.hold("saverules");
    vm.artist_separation_min.set(90);
    let gold = bench.row("GOLD");
    gold.artist.set("45");
    vm.save_command.execute(&Value::Null);
    wait_until("l'envoi", || vm.is_busy.get());
    vm.artist_separation_min.set(95);
    gold.artist.set("50");
    gate.notify_one();
    wait_until("l'enregistrement", || !vm.save_command.is_running());
    assert_eq!(bench.store.state().rules.artist_separation_min, 90);
    assert_eq!((vm.artist_separation_min.get(), gold.artist.get().as_str()), (95, "50"));
    assert!(vm.is_dirty.get() && gold.is_dirty.get());
    run(&vm.save_command);
    assert_eq!(bench.store.state().rules.artist_separation_min, 95);
    assert_eq!(bench.store.state().category_rules[&2].artist_separation_min, Some(50));
    assert!(!vm.is_dirty.get());
}

#[test]
fn a_refused_reload_is_told_and_keeps_the_edits() {
    let bench = Bench::new();
    let vm = &bench.vm;
    vm.artist_separation_min.set(90);
    bench.store.state().fail_on_read.insert("categories");
    run(&vm.revert_command);
    assert!(vm.has_error.get());
    assert_eq!(bench.status(), "Règles indisponibles : base injoignable");
    assert!(vm.is_dirty.get());
    assert_eq!(vm.artist_separation_min.get(), 90);
}

#[test]
fn a_closed_editor_is_freed() {
    let bench = Bench::new();
    let (vm, row) = (Rc::downgrade(&bench.vm), Rc::downgrade(&bench.row("GOLD")));
    drop(bench);
    assert!(vm.upgrade().is_none());
    assert!(row.upgrade().is_none());
}
