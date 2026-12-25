//! Editeurs de cue et de mix dans le poste : `EditorTests.cs`, `AntenneLiveEditTests.cs` (reperes d'une ligne), et la part de `ListenVolumeTests.cs` et
//! `ListenFromPointTests.cs` qui les ouvre.

use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use radio_audio::TimeSpan;
use radio_client_core::{Result, cue_store::CueStore};
use radio_client_presentation::{
    editors::{CueEditorScreenViewModel, MixEditorScreenViewModel},
    library::MediaLibraryScreenViewModel,
    services::CueEditorSettings,
    shell::Screen,
    shortcuts::{ShortcutScope, shortcut_catalog},
    view_models::{CueEditorViewModel, ItemStatus, MixEditorViewModel, PlaylistItemViewModel, PlayoutMode},
};
use radio_contracts::{ItemKind, ManualCuesDto, MediaCueDto, MediaQueryDto, cue_none_rules, cue_rules};
use radio_ui::instruments::{CueMarker, MixHandle};

use crate::{
    antenne::RecordingAir,
    cue_editor_view_model::row,
    harness::{DemoPost, seconds, wait, wait_until},
    support::{closing_is_refused, finish, post, press, run, run_with},
};

type Line = Rc<PlaylistItemViewModel>;

fn first_queued(post: &DemoPost) -> Line {
    let lines = post.main().playlist.to_vec();
    let is_long = |line: &Line| line.status.get() == ItemStatus::Queued && line.duration > seconds(60);
    lines.into_iter().find(is_long).unwrap()
}

fn cue_screen(post: &DemoPost) -> Rc<CueEditorScreenViewModel> {
    post.shell.screen("cue").unwrap()
}

fn mix_screen(post: &DemoPost) -> Rc<MixEditorScreenViewModel> {
    post.shell.screen("mix").unwrap()
}

fn is_on(post: &DemoPost, key: &str) -> bool {
    post.shell.current_screen().unwrap().base().key == key
}

/// Ctrl+E sur la ligne choisie, l'element lu.
fn open_cue(post: &DemoPost) -> Rc<CueEditorViewModel> {
    assert!(press(post, "Ctrl+E"));
    let screen = cue_screen(post);
    wait_until("l'editeur de cue", || {
        screen
            .editor
            .get()
            .is_some_and(|editor| editor.media_item_id().is_some() && !editor.is_busy.get())
    });
    post.tick(1);
    screen.editor.get().unwrap()
}

fn open_mix(post: &DemoPost) -> Rc<MixEditorViewModel> {
    assert!(press(post, "Ctrl+Shift+X"));
    let screen = mix_screen(post);
    wait_until("l'editeur de mix", || {
        screen
            .editor
            .get()
            .is_some_and(|editor| editor.is_loaded.get() && !editor.is_busy.get())
    });
    post.tick(1);
    screen.editor.get().unwrap()
}

// ---- editeur de cue

#[test]
fn suppr_removes_the_outro_for_good() {
    let post = post();
    post.main().selected_item.set(Some(first_queued(&post)));
    let editor = open_cue(&post);
    let bins = editor.main_markers.iter().filter(|row| row.can_be_none()).count();
    assert_eq!((editor.main_markers.len(), bins), (5, 3), "jamais le debut ni la fin");

    editor.seek(editor.duration_ms.get() / 2);
    press(&post, "R");
    assert!(editor.outro_start_ms().is_some());
    press(&post, "Delete");
    assert_eq!(editor.outro_start_ms(), None);
    assert_eq!(row(&editor, CueMarker::OutroStart).origin_text(), "supprimé");
    press(&post, "Shift+Delete");
    assert!(!row(&editor, CueMarker::OutroStart).is_none(), "retour a l'automatique");
}

#[test]
fn ctrl_e_on_the_playlist_opens_the_cue_editor_and_cursor_then_key_sets_markers() {
    let post = post();
    let line = first_queued(&post);
    post.main().selected_item.set(Some(line.clone()));
    let screen = cue_screen(&post);
    let editor = open_cue(&post);
    assert!(is_on(&post, "cue"));
    assert_eq!(editor.title.get(), line.title);
    assert!(screen.has_content() && !screen.is_empty());

    // Curseur a 30 s, puis N ; Espace n'est pas PLAY NEXT ici.
    editor.seek(30_000);
    press(&post, "N");
    assert_eq!(editor.intro_end_ms(), Some(30_000));
    assert!(editor.is_dirty.get());
    assert_eq!(screen.base().badge.get(), "●");
    press(&post, "Shift+Right");
    assert_eq!(editor.playhead_ms.get(), 31_000);
    press(&post, "S");
    assert_eq!(editor.segue_ms(), Some(31_000));
    press(&post, "Ctrl+Z");
    assert_ne!(editor.segue_ms(), Some(31_000));
    press(&post, "Add");
    assert!(editor.view_length_ms.get() < editor.duration_ms.get());

    // Fermer le poste demande aussi, et ramene a l'editeur.
    post.shell.navigate("antenne");
    assert!(post.shell.needs_close_confirmation());
    assert!(closing_is_refused(&post).starts_with("Fermer sans enregistrer les marqueurs de « "));
    assert!(is_on(&post, "cue") && editor.is_dirty.get());

    // Échap : confirmation ; « Continuer l'édition » garde l'editeur.
    press(&post, "Escape");
    wait_until("la confirmation", || post.dialogs.current.get().is_some());
    let dialog = post.dialogs.current.get().unwrap();
    assert_eq!(dialog.verb(), "Fermer sans enregistrer");
    let question = post.answer(false);
    assert!(
        question.starts_with("Fermer sans enregistrer les marqueurs de « ") && question.contains(&line.title),
        "{question}"
    );
    assert!(is_on(&post, "cue"));

    // Ctrl+S enregistre ; Entrée ferme et revient a l'antenne.
    press(&post, "Ctrl+S");
    wait_until("l'enregistrement", || !editor.is_dirty.get());
    assert!(!post.shell.needs_close_confirmation());
    assert_eq!(screen.base().badge.get(), "");
    press(&post, "Return");
    wait_until("la fermeture", || is_on(&post, "antenne"));
    assert!(!screen.has_content());
}

#[test]
fn the_empty_cue_editor_goes_back_on_escape_and_f1_shows_its_keys() {
    let post = post();
    let screen = cue_screen(&post);
    post.shell.navigate("cue");
    assert!(screen.is_empty());
    assert!(!screen.screen().keys.is_empty());
    press(&post, "F1");
    assert!(screen.screen().show_keys.get());
    press(&post, "Escape");
    assert!(
        !screen.screen().show_keys.get() && is_on(&post, "cue"),
        "Échap ferme d'abord l'aide"
    );
    press(&post, "Escape");
    assert!(is_on(&post, "antenne"));
}

/// Les preferences du poste survivent a l'editeur.
#[test]
fn the_advanced_pane_and_the_wave_scale_are_remembered_by_the_post() {
    let post = post();
    let path = post.data_dir.join("cue-editor.json");
    post.main().selected_item.set(Some(first_queued(&post)));
    let editor = open_cue(&post);
    assert!(!editor.show_advanced.get() && editor.wave_normalized.get());
    editor.show_advanced.set(true);
    editor.wave_normalized.set(false);
    radio_client_presentation::abstractions::flush_disk();
    let saved = wait(CueEditorSettings::load(path.clone()));
    assert!(saved.show_advanced && !saved.wave_normalized);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("\"showAdvanced\": true") && text.contains("\"waveNormalized\": false"),
        "{text}"
    );

    press(&post, "Escape");
    wait_until("la fermeture", || is_on(&post, "antenne"));
    let again = open_cue(&post);
    assert!(again.show_advanced.get() && !again.wave_normalized.get());
}

/// Depuis la mediatheque, l'editeur s'ouvre sur la fiche, et Fermer y revient.
#[test]
fn the_library_opens_the_sheet_and_closing_goes_back_to_it() {
    let post = post();
    let library: Rc<MediaLibraryScreenViewModel> = post.shell.screen("mediatheque").unwrap();
    post.shell.navigate("mediatheque");
    let store = post.session.media.clone();
    let query = MediaQueryDto {
        kind: Some(ItemKind::Music),
        take: 1,
        ..MediaQueryDto::default()
    };
    let id = wait(async move { store.page(&query).await }).unwrap().items[0].id;
    library.cue_editor_requested.raise(&id);
    let screen = cue_screen(&post);
    wait_until("la fiche", || {
        screen.editor.get().is_some_and(|editor| editor.media_item_id() == Some(id))
    });
    assert!(!screen.is_playlist_line() && !screen.can_save_to_library());
    assert_eq!(screen.screen().return_text(), "Retour à Médiathèque");
    press(&post, "Escape");
    wait_until("la fermeture", || is_on(&post, "mediatheque"));
}

// ---- reperes d'une ligne de la playlist

/// Note ce que la mediatheque recoit. `is_analyzed` : l'analyse donne une outro et un enchainement ; `is_older` : serveur d'avant le contrat 1.37.
struct Library {
    inner: Arc<dyn CueStore>,
    saved: Mutex<Vec<(i64, ManualCuesDto)>>,
    is_analyzed: bool,
    is_older: bool,
}

impl Library {
    fn saved(&self) -> Vec<(i64, ManualCuesDto)> {
        self.saved.lock().unwrap().clone()
    }
}

#[async_trait]
impl CueStore for Library {
    async fn get(&self, id: i64) -> Result<Option<MediaCueDto>> {
        let Some(mut media) = self.inner.get(id).await? else {
            return Ok(None);
        };
        if self.is_analyzed {
            let cue_out = media.auto.cue_out_ms.unwrap_or(media.duration_ms);
            media.auto.outro_start_ms = Some(cue_out - 9000);
            media.auto.segue_ms = Some(cue_out - 4000);
            let none = (!self.is_older).then_some(false);
            media.manual = ManualCuesDto {
                no_intro: none,
                no_outro: none,
                no_segue: none,
                ..ManualCuesDto::default()
            };
            media.effective = cue_rules::effective(&media.auto, &media.manual, media.duration_ms);
        }
        Ok(Some(media))
    }

    async fn save(&self, id: i64, manual: &ManualCuesDto) -> Result<MediaCueDto> {
        self.saved.lock().unwrap().push((id, manual.clone()));
        if !self.is_analyzed {
            return self.inner.save(id, manual).await;
        }
        let mut media = self.get(id).await?.unwrap();
        media.effective = cue_rules::effective(&media.auto, manual, media.duration_ms);
        media.manual = manual.clone();
        Ok(media)
    }

    fn none_unavailable_reason(&self) -> Option<&'static str> {
        self.is_older.then_some(cue_none_rules::TOO_OLD)
    }
}

struct LineRig {
    post: DemoPost,
    line: Line,
    library: Arc<Library>,
    air: Rc<RecordingAir>,
}

impl LineRig {
    /// Une ligne issue de la mediatheque, choisie ; l'antenne passe par un controleur qui note.
    fn new(is_analyzed: bool, is_older: bool) -> Self {
        let post = post();
        let main = post.main();
        let store = post.session.media.clone();
        let query = MediaQueryDto {
            kind: Some(ItemKind::Music),
            take: 5,
            ..MediaQueryDto::default()
        };
        let page = wait(async move { store.page(&query).await }).unwrap();
        let id = page.items.iter().find(|item| !item.is_missing).unwrap().id;
        let anchor = first_queued(&post);
        let (on, after) = (main.clone(), anchor.clone());
        wait(async move { on.insert_media_after(id, Some(&after)).await }).unwrap();
        let line = main.playlist.get(main.playlist.index_of(&anchor).unwrap() + 1).unwrap();
        assert_eq!(line.media_item_id, Some(id));
        let library = Arc::new(Library {
            inner: post.session.media_cues(),
            saved: Mutex::default(),
            is_analyzed,
            is_older,
        });
        post.session.set_media_cues(library.clone());
        if is_analyzed {
            // Ligne generee avant l'analyse.
            let card = library.clone();
            let mut cues = wait(async move { card.get(id).await }).unwrap().unwrap().effective;
            cues.outro_start_ms = None;
            cues.segue_ms = None;
            line.cues.replace(Some(cues));
        }
        let air = Rc::new(RecordingAir::default());
        main.set_air(Some(air.clone()));
        main.selected_item.set(Some(line.clone()));
        post.tick(3);
        Self { post, line, library, air }
    }

    /// Debut deplace au curseur, au clavier.
    fn move_start(&self, editor: &CueEditorViewModel, by_ms: i32) {
        run_with(&editor.seek_to_command, editor.cue_in_ms() + by_ms);
        assert!(press(&self.post, "I"));
        assert!(editor.is_dirty.get());
    }

    fn line_segue(&self) -> Option<i32> {
        self.line.cues.borrow().as_ref().unwrap().segue_ms
    }
}

#[test]
fn ctrl_e_on_a_line_edits_its_cues_with_set_cues_and_leaves_the_library_alone_unless_the_box_is_checked() {
    let rig = LineRig::new(false, false);
    let editor = open_cue(&rig.post);
    let screen = cue_screen(&rig.post);
    assert!(screen.is_playlist_line() && screen.can_save_to_library());
    assert!(!screen.also_save_to_library(), "decochee par defaut");
    let text = screen.playlist_line_text();
    assert!(
        text.starts_with(&format!("Repères de la ligne de {} dans la playlist", rig.line.time_text())),
        "{text}"
    );
    assert_eq!(editor.media_item_id(), Some(rig.line.id), "la cle de l'editeur est la ligne");

    rig.move_start(&editor, 1500);
    finish(&editor.save_command);
    assert_eq!(editor.status.get(), "Marqueurs enregistrés");
    assert_eq!(rig.air.calls().len(), 1, "{:?}", rig.air.calls());
    assert!(rig.library.saved().is_empty(), "case decochee");
    assert_eq!(rig.line.cues.borrow().as_ref().unwrap().cue_in_ms, editor.cue_in_ms());
    assert_eq!(rig.post.main().last_info.get(), "Repères appliqués à la playlist");

    screen.set_also_save_to_library(true);
    rig.move_start(&editor, 500);
    finish(&editor.save_command);
    assert_eq!(rig.air.calls().len(), 2);
    let saved = rig.library.saved();
    assert_eq!(saved.len(), 1);
    assert_eq!(Some(saved[0].0), rig.line.media_item_id);
    assert_eq!(
        rig.post.main().last_info.get(),
        "Repères appliqués à la playlist et enregistrés dans la médiathèque"
    );

    // Quitter l'ecran decoche la case, l'edition reste.
    rig.post.shell.navigate("antenne");
    assert!(!screen.also_save_to_library() && screen.has_content());
}

#[test]
fn a_refused_set_cues_writes_nothing_to_the_library_and_keeps_the_edit() {
    let rig = LineRig::new(false, false);
    rig.air.refusal.replace(Some("Cet élément n'est plus en attente.".to_owned()));
    let editor = open_cue(&rig.post);
    cue_screen(&rig.post).set_also_save_to_library(true);
    rig.move_start(&editor, 1500);
    finish(&editor.save_command);
    assert_eq!(
        editor.status.get(),
        "Échec de l'enregistrement : Cet élément n'est plus en attente."
    );
    assert!(editor.is_dirty.get(), "rien n'est perdu");
    assert!(rig.library.saved().is_empty());
}

#[test]
fn a_line_without_outro_nor_segue_is_shown_as_not_set_and_saving_its_start_writes_no_removal_to_the_library() {
    let rig = LineRig::new(true, false);
    let editor = open_cue(&rig.post);
    let (outro, segue) = (row(&editor, CueMarker::OutroStart), row(&editor, CueMarker::Segue));
    assert_eq!(outro.origin_text(), "non posé", "personne ne l'a supprimee");
    assert_eq!(segue.origin_text(), "non posé");
    assert!(!segue.can_remove());
    assert!(segue.can_reset(), "« Auto » remet l'enchaînement de l'analyse");

    cue_screen(&rig.post).set_also_save_to_library(true);
    rig.move_start(&editor, 1500);
    finish(&editor.save_command);
    let saved = rig.library.saved();
    assert_eq!(saved.len(), 1);
    assert_eq!((saved[0].1.no_outro, saved[0].1.no_segue), (None, None));
    assert_eq!(rig.line_segue(), None, "la ligne garde ce qu'elle avait");
    let cues = rig.line.cues.borrow().clone().unwrap();
    assert_eq!((cues.outro_start_ms, cues.cue_in_ms), (None, editor.cue_in_ms()));
}

#[test]
fn against_an_older_server_a_line_without_segue_keeps_it_absent_and_never_says_removed() {
    let rig = LineRig::new(true, true);
    let editor = open_cue(&rig.post);
    let segue = row(&editor, CueMarker::Segue);
    assert_ne!(segue.origin_text(), "supprimé");
    assert!(!segue.can_remove());

    rig.move_start(&editor, 1500);
    finish(&editor.save_command);
    assert_eq!(rig.line_segue(), None, "l'analyse ne revient pas sans qu'on l'ait demande");

    run(&segue.reset_command);
    finish(&editor.save_command);
    assert!(rig.line_segue().is_some());
    assert!(rig.library.saved().is_empty(), "case décochée");
}

// ---- editeur de mix

#[test]
fn mix_editor_opens_on_the_transition_and_handles_move_with_keys() {
    let post = post();
    let previous = first_queued(&post);
    post.main().selected_item.set(Some(previous.clone()));
    let screen = mix_screen(&post);
    assert_eq!(screen.handles[0].value_text(), "");
    let mix = open_mix(&post);
    assert!(is_on(&post, "mix"));
    assert_eq!(mix.previous_title(), previous.title);
    let segue = mix.segue_ms();
    press(&post, "Shift+Right");
    assert_eq!(mix.segue_ms(), segue + 1000);
    press(&post, "D3");
    assert_eq!(mix.selected_handle.get(), MixHandle::PrevFadeEnd);
    assert!(screen.handles[2].is_selected() && !screen.handles[0].is_selected());
    assert_eq!(screen.handles[0].value_text(), mix.segue_text());
    assert!(mix.is_dirty() && !mix.overlap_text().is_empty());
    assert_eq!(screen.base().badge.get(), "●");
    post.shell.navigate("antenne");
    assert_eq!(closing_is_refused(&post), "Fermer sans appliquer la transition ?");
    assert!(is_on(&post, "mix"));

    press(&post, "Ctrl+Z");
    assert!(!mix.is_dirty(), "retour a la transition d'origine");
    assert_eq!(screen.base().badge.get(), "");
    press(&post, "Escape");
    wait_until("la fermeture", || is_on(&post, "antenne"));
    assert!(!screen.has_content());
}

#[test]
fn mix_editor_applies_to_the_playlist() {
    let post = post();
    let line = first_queued(&post);
    post.main().selected_item.set(Some(line.clone()));
    let mix = open_mix(&post);
    run_with(&mix.nudge_command, -500);
    press(&post, "Return");
    wait_until("la fermeture", || is_on(&post, "antenne"));
    assert_eq!(line.id, mix.previous_entry_id());
    assert_eq!(line.cues.borrow().as_ref().unwrap().segue_ms, Some(mix.segue_ms()));
}

#[test]
fn an_unapplied_transition_is_confirmed_before_closing() {
    let post = post();
    post.main().selected_item.set(Some(first_queued(&post)));
    let mix = open_mix(&post);
    run_with(&mix.nudge_command, 500);
    press(&post, "Escape");
    assert_eq!(post.answer(false), "Fermer sans appliquer la transition ?");
    assert!(is_on(&post, "mix"));
    press(&post, "Escape");
    post.answer(true);
    wait_until("la fermeture", || is_on(&post, "antenne"));
    assert_eq!(mix_screen(&post).base().badge.get(), "");
}

#[test]
fn both_editors_route_shift_p_and_it_is_listed_without_contradiction() {
    for scope in [ShortcutScope::CueEditor, ShortcutScope::MixEditor] {
        assert!(shortcut_catalog::uses_in(scope).iter().any(|key| key.gesture == "Shift+P"));
    }
    assert!(shortcut_catalog::contradictions().is_empty());

    let post = post();
    post.main().selected_item.set(Some(first_queued(&post)));
    let cue = open_cue(&post);
    run_with(&cue.select_marker_command, CueMarker::Segue);
    press(&post, "Shift+P");
    assert_eq!(Some(cue.playhead_ms.get()), cue.segue_ms());
    cue.stop_audition();
}

// ---- volume de l'ecoute

#[test]
fn moving_the_volume_while_listening_in_the_cue_editor_leaves_the_sheet_untouched() {
    let post = post();
    post.main().selected_item.set(Some(first_queued(&post)));
    let editor = open_cue(&post);
    let screen = cue_screen(&post);
    let sheet = (editor.gain_db(), editor.gain_is_manual(), editor.cue_in_ms(), editor.cue_out_ms());
    run(&editor.toggle_play_command);
    assert!(editor.is_playing.get(), "{}", editor.status.get());

    let volume = screen.listen_volume().unwrap();
    volume.set_percent(40.0);
    post.tick(2);
    assert!(post.config.read(|config| config.listen_volume.cue_percent == 40));
    assert!(editor.is_playing.get(), "le volume ne coupe pas l'ecoute");
    assert!(!editor.is_dirty.get());
    assert_eq!(
        (editor.gain_db(), editor.gain_is_manual(), editor.cue_in_ms(), editor.cue_out_ms()),
        sheet
    );
    assert_eq!(screen.base().badge.get(), "");
    assert!(!Rc::ptr_eq(&volume, &mix_screen(&post).listen_volume().unwrap()));
    editor.stop_audition();
}

#[test]
fn moving_the_volume_in_the_mix_editor_changes_neither_the_transition_nor_the_playlist() {
    let post = post();
    let line = first_queued(&post);
    post.main().selected_item.set(Some(line.clone()));
    let mix = open_mix(&post);
    let (transition, cues) = (mix.transition(), line.cues.borrow().clone());
    run(&mix.toggle_play_command);
    mix_screen(&post).listen_volume().unwrap().set_percent(25.0);
    post.tick(2);
    assert!(post.config.read(|config| config.listen_volume.mix_percent == 25));
    assert!(!mix.is_dirty());
    assert_eq!(mix.transition(), transition);
    assert_eq!(*line.cues.borrow(), cues);
    mix.stop_audition();
}

// ---- le poste derriere un editeur

#[test]
fn rail_lists_the_editors_and_editor_screens_keep_space_away_from_the_antenna() {
    let post = post();
    let main = post.main();
    run_with(&main.set_mode_command, PlayoutMode::Assist);
    let current = main.current.get();
    let rail: Vec<_> = post.shell.items().iter().map(|item| item.key).collect();
    let studio = [
        "antenne",
        "cartoucheur",
        "programmation",
        "mediatheque",
        "piges",
        "cue",
        "mix",
        "voicetrack",
    ];
    assert_eq!(rail[..studio.len()], studio);
    let titles: Vec<_> = post.shell.palette.all().iter().map(|command| command.title.clone()).collect();
    assert!(
        titles
            .iter()
            .any(|title| title == "Aller à : Éditeur de cue" || title == "Aller à : Cue")
    );
    assert!(titles.iter().any(|title| title.starts_with("Voice track pendant")));
    for key in ["cue", "mix", "voicetrack"] {
        post.shell.navigate(key);
        press(&post, "Space");
        assert_eq!(main.current.get(), current, "Espace ne lance jamais PLAY NEXT depuis un editeur");
        assert!(post.shell.show_on_air_strip());
    }
}

/// Fermer un editeur ne laisse rien derriere lui.
#[test]
fn closed_editors_go_away() {
    let post = post();
    post.main().selected_item.set(Some(first_queued(&post)));
    let cue = Rc::downgrade(&open_cue(&post));
    press(&post, "Escape");
    wait_until("la fermeture", || is_on(&post, "antenne"));
    let mix = Rc::downgrade(&open_mix(&post));
    press(&post, "Escape");
    wait_until("la fermeture", || is_on(&post, "antenne"));
    post.clock.advance(TimeSpan::from_millis(40));
    assert!(cue.upgrade().is_none(), "l'editeur de cue reste");
    assert!(mix.upgrade().is_none(), "l'editeur de mix reste");
}
