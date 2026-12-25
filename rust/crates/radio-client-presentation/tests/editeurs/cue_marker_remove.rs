//! `CueMarkerRemoveTests.cs` : « Supprimer » un marqueur (contrat 1.37). La fin d'intro, l'outro et l'enchainement peuvent disparaitre pour de bon ; revenir a
//! l'automatique est un geste a part. Avec un serveur plus ancien, « Supprimer » n'est pas offert et le poste dit pourquoi.

use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use radio_client_core::{Result, cue_store::CueStore};
use radio_client_presentation::{
    services::{ManualUiClock, demo_cue_store::NoAudition},
    view_models::{CueEditorViewModel, CueSource, cue_editor_view_model::removed_text, cue_time},
};
use radio_contracts::{CuePointsDto, ManualCuesDto, MediaCueDto, cue_none_rules, cue_rules};
use radio_ui::instruments::CueMarker;

use crate::{
    cue_editor_view_model::{load, row},
    support::{finish, run, run_with},
};

/// Applique la regle du contrat, comme un serveur 1.37 (ou plus ancien : drapeaux ignores).
struct Store {
    item: Mutex<MediaCueDto>,
    last_saved: Mutex<Option<ManualCuesDto>>,
    is_older: bool,
}

impl Store {
    fn new(is_older: bool, has_intro: bool) -> Arc<Self> {
        let auto = CuePointsDto {
            cue_in_ms: 100,
            cue_out_ms: Some(184_000),
            intro_end_ms: has_intro.then_some(9000),
            outro_start_ms: Some(175_000),
            segue_ms: Some(180_000),
            gain_db: -2.0,
            ..CuePointsDto::default()
        };
        let none = (!is_older).then_some(false);
        let manual = ManualCuesDto {
            no_intro: none,
            no_outro: none,
            no_segue: none,
            ..ManualCuesDto::default()
        };
        let item = MediaCueDto {
            media_item_id: 7,
            title: "Titre".to_owned(),
            artist: "Artiste".to_owned(),
            duration_ms: 185_000,
            effective: cue_rules::effective(&auto, &manual, 185_000),
            auto,
            manual,
            loudness_lufs: Some(-14.0),
            replay_gain_db: Some(-2.0),
            ..MediaCueDto::default()
        };
        Arc::new(Self {
            item: Mutex::new(item),
            last_saved: Mutex::default(),
            is_older,
        })
    }

    fn last_saved(&self) -> ManualCuesDto {
        self.last_saved.lock().unwrap().clone().unwrap()
    }
}

#[async_trait]
impl CueStore for Store {
    async fn get(&self, _: i64) -> Result<Option<MediaCueDto>> {
        Ok(Some(self.item.lock().unwrap().clone()))
    }

    async fn save(&self, _: i64, manual: &ManualCuesDto) -> Result<MediaCueDto> {
        *self.last_saved.lock().unwrap() = Some(manual.clone());
        let mut item = self.item.lock().unwrap();
        let known = &item.manual;
        let kept = |value: Option<i32>, sent: Option<bool>, stored: Option<bool>| {
            (!self.is_older).then(|| cue_none_rules::merge(value, sent, stored == Some(true)))
        };
        let stored = ManualCuesDto {
            no_intro: kept(manual.intro_end_ms, manual.no_intro, known.no_intro),
            no_outro: kept(manual.outro_start_ms, manual.no_outro, known.no_outro),
            no_segue: kept(manual.segue_ms, manual.no_segue, known.no_segue),
            ..manual.clone()
        };
        item.effective = cue_rules::effective(&item.auto, &stored, item.duration_ms);
        item.manual = stored;
        Ok(item.clone())
    }

    fn none_unavailable_reason(&self) -> Option<&'static str> {
        self.is_older.then_some(cue_none_rules::TOO_OLD)
    }
}

fn open(store: &Arc<Store>) -> Rc<CueEditorViewModel> {
    let vm = CueEditorViewModel::new(CueSource::Store(store.clone()), Arc::new(NoAudition), &ManualUiClock::default());
    load(&vm, 7);
    vm
}

#[test]
fn removing_the_outro_and_the_segue_keeps_them_absent_after_saving_and_auto_brings_them_back() {
    let store = Store::new(false, true);
    let vm = open(&store);
    assert_eq!(vm.outro_start_ms(), Some(175_000), "valeur de l'analyse");
    let (outro, segue) = (row(&vm, CueMarker::OutroStart), row(&vm, CueMarker::Segue));
    assert!(outro.can_remove());

    run(&outro.remove_command);
    run_with(&vm.select_marker_command, CueMarker::Segue);
    assert!(vm.handle_key("Delete"));

    assert_eq!((vm.outro_start_ms(), vm.segue_ms()), (None, None));
    assert_eq!(outro.origin_text(), "supprimé");
    assert_eq!(outro.reset_label(), "Auto");
    assert!(!segue.can_remove(), "déjà supprimé");
    assert_eq!(
        vm.air_length_text(),
        cue_time::format(184_000 - 100),
        "le titre passe jusqu'à sa fin"
    );
    assert_eq!(vm.status.get(), "Enchaînement supprimé : le titre ira jusqu'à sa fin");
    assert!(vm.fade_out_text().contains("sans fondu de sortie"));
    assert_eq!(outro.remove_hint(), "Outro supprimée : « Auto » la remet");

    finish(&vm.save_command);
    let saved = store.last_saved();
    assert_eq!((saved.no_outro, saved.no_segue), (Some(true), Some(true)));
    assert_eq!(saved.no_intro, None, "intro non touchée : inchangée");
    assert_eq!(saved.outro_start_ms, None);

    load(&vm, 7);
    assert_eq!(vm.outro_start_ms(), None, "relu tel qu'enregistré");
    assert!(segue.is_none());

    run_with(&vm.select_marker_command, CueMarker::OutroStart);
    assert!(vm.handle_key("Shift+Delete"));
    assert_eq!(vm.outro_start_ms(), Some(175_000));
    assert_eq!(outro.origin_text(), "auto");
    run_with(&vm.select_marker_command, CueMarker::Segue);
    assert!(vm.handle_key("Shift+Back"), "Maj+Retour arrière, comme Maj+Suppr");
    assert_eq!(vm.segue_ms(), Some(180_000));
    finish(&vm.save_command);
    let saved = store.last_saved();
    assert_eq!((saved.no_outro, saved.no_segue), (Some(false), Some(false)));
}

#[test]
fn placing_the_marker_again_or_undoing_cancels_the_removal() {
    let store = Store::new(false, true);
    let vm = open(&store);
    vm.remove_marker(CueMarker::IntroEnd);
    assert_eq!(vm.intro_end_ms(), None);
    run(&vm.undo_command);
    assert_eq!(vm.intro_end_ms(), Some(9000));
    assert!(!row(&vm, CueMarker::IntroEnd).is_none());

    vm.remove_marker(CueMarker::OutroStart);
    vm.seek(170_000);
    vm.set_marker_at_cursor(CueMarker::OutroStart);
    assert_eq!(vm.outro_start_ms(), Some(170_000));
    assert_eq!(row(&vm, CueMarker::OutroStart).origin_text(), "manuel");
    finish(&vm.save_command);
    let saved = store.last_saved();
    assert_eq!(saved.outro_start_ms, Some(170_000));
    assert_ne!(saved.no_outro, Some(true), "la valeur posée remplace la suppression");
}

#[test]
fn start_and_end_are_never_removed_for_good() {
    let vm = open(&Store::new(false, true));
    assert!(!row(&vm, CueMarker::CueIn).can_be_none());
    assert!(!row(&vm, CueMarker::CueOut).can_be_none());
    assert!(!row(&vm, CueMarker::CueIn).can_remove());
    vm.move_marker(CueMarker::CueIn, 2000, false);
    run_with(&vm.select_marker_command, CueMarker::CueIn);
    vm.handle_key("Delete");
    assert_eq!(vm.cue_in_ms(), 100, "Suppr garde pour le début son retour à l'automatique");
}

#[test]
fn an_older_server_is_never_sent_the_flags_and_the_editor_says_why() {
    let store = Store::new(true, true);
    let vm = open(&store);
    let outro = row(&vm, CueMarker::OutroStart);
    assert!(outro.can_be_none(), "le bouton reste visible, grisé");
    assert!(!outro.can_remove());
    assert_eq!(outro.remove_hint(), cue_none_rules::TOO_OLD);

    vm.move_marker(CueMarker::OutroStart, 170_000, false);
    run_with(&vm.select_marker_command, CueMarker::OutroStart);
    vm.handle_key("Delete");
    assert_eq!(vm.outro_start_ms(), Some(175_000), "l'ancien geste");
    let status = vm.status.get();
    assert!(
        status.contains("retour à l'automatique") && status.contains("contrat 1.37"),
        "{status}"
    );

    vm.move_marker(CueMarker::Segue, 179_000, false);
    finish(&vm.save_command);
    let saved = store.last_saved();
    assert_eq!(saved.no_intro, None);
    assert_ne!(saved.no_segue, Some(true), "jamais « aucun » vers un serveur qui l'ignorerait");
    assert_ne!(saved.no_outro, Some(true));
}

#[test]
fn an_absent_marker_has_nothing_to_remove_and_the_bins_are_named() {
    let vm = open(&Store::new(false, false));
    let intro = row(&vm, CueMarker::IntroEnd);
    assert_eq!(vm.intro_end_ms(), None);
    assert!(!intro.can_remove());
    assert_eq!(intro.remove_hint(), "Intro : aucun marqueur à supprimer");
    run_with(&vm.select_marker_command, CueMarker::IntroEnd);
    assert!(vm.handle_key("Delete"));
    assert!(!vm.is_dirty.get(), "Suppr sur un marqueur absent ne modifie rien");
    assert_eq!(vm.status.get(), "Intro : aucun marqueur à supprimer");

    assert_eq!(row(&vm, CueMarker::OutroStart).remove_name(), "Supprimer le début d'outro");
    assert_eq!(row(&vm, CueMarker::Segue).remove_name(), "Supprimer l'enchaînement");
    assert_eq!(removed_text(CueMarker::IntroEnd), "Intro supprimée");
    assert_eq!(removed_text(CueMarker::OutroStart), "Outro supprimée");
}
