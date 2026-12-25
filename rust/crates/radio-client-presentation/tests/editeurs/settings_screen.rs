//! La moitie « Paramètres » de `SettingsAndHelpTests.cs` et `ThemeDesignerTests.cs`, sans la fenetre.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use radio_audio::{AudioApi, AudioDeviceInfo, recording::AudioInputDeviceInfo};
use radio_automation::remote::{ConsoleActionKind, ConsoleDriver};
use radio_client_core::{
    ClientConfig,
    client_themes::{self, Palette},
    settings::{AudioDeviceCatalog, BusKind},
};
use radio_client_presentation::{
    abstractions::flush_disk,
    services::StubDialogService,
    settings::{PosteSettingsOptions, PosteSettingsPage, PosteSettingsScreenViewModel, ThemeDesignerViewModel, reserved},
    shell::{PaletteCommand, Screen},
    shortcuts::{KeyChord, KeyModifiers, ShortcutScope, shortcut_catalog},
    view_models::console_settings_view_model::{ConsoleActionOption, ConsoleDriverOption},
};
use radio_contracts::{DateTime, UserRole, theme_guard};

use crate::{
    harness::{DemoPost, PostOptions, wait, wait_until},
    support::{can, finish, press, run, run_with, screens},
};

struct StudioDevices;

impl AudioDeviceCatalog for StudioDevices {
    fn outputs(&self) -> Vec<AudioDeviceInfo> {
        let output = |id: &str, name: &str, is_default| AudioDeviceInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            api: AudioApi::WasapiShared,
            is_default,
            channels: 2,
        };
        vec![output("out-1", "Sortie studio 1-2", true), output("out-2", "Casque régie", false)]
    }

    fn inputs(&self) -> Vec<AudioInputDeviceInfo> {
        vec![AudioInputDeviceInfo {
            id: "in-1".to_owned(),
            name: "Micro studio (XLR 1)".to_owned(),
            api: AudioApi::WasapiShared,
            is_default: true,
            channels: 1,
            sample_rate: 48000,
        }]
    }
}

struct Bench {
    post: DemoPost,
    screen: Rc<PosteSettingsScreenViewModel>,
    motion: Rc<RefCell<Vec<bool>>>,
    /// Les couleurs du poste.
    colors: Rc<RefCell<Palette>>,
}

impl Bench {
    fn open(role: Option<UserRole>, page: PosteSettingsPage) -> Self {
        let motion = Rc::<RefCell<Vec<bool>>>::default();
        let colors = Rc::new(RefCell::new(theme_guard::origin_palette()));
        let (moved, painted) = (motion.clone(), colors.clone());
        let post = DemoPost::open(PostOptions {
            role,
            screens: screens(),
            console_screens: Some(Box::new(move |screens, console| {
                let console = console.clone();
                screens.with("parametres", move |site| {
                    let (moved, painted) = (moved.clone(), painted.clone());
                    PosteSettingsScreenViewModel::new(
                        site,
                        PosteSettingsOptions {
                            catalog: Arc::new(StudioDevices),
                            console: Some(console.clone()),
                            system_reduces_motion: Rc::new(|| true),
                            apply_motion: Rc::new(move |reduced| moved.borrow_mut().push(reduced)),
                            apply_theme: Some(Rc::new(move |palette| {
                                painted.replace(palette.clone());
                                Ok(())
                            })),
                            ..PosteSettingsOptions::default()
                        },
                    )
                })
            })),
            ..PostOptions::default()
        });
        post.shell.navigate("parametres");
        let screen: Rc<PosteSettingsScreenViewModel> = post.shell.screen("parametres").unwrap();
        screen.selected_page.set(page);
        wait_until("les peripheriques", || screen.settings.get().output_devices.len() > 1);
        Self {
            post,
            screen,
            motion,
            colors,
        }
    }

    fn on(page: PosteSettingsPage) -> Self {
        Self::open(None, page)
    }

    fn saved(&self) -> ClientConfig {
        flush_disk();
        ClientConfig::load(Some(&self.post.data_dir.join("client.json")))
    }

    fn has_error(&self) -> bool {
        self.screen.settings.get().has_error.get()
    }

    fn command(&self, title: &str) -> Rc<PaletteCommand> {
        let all = self.post.shell.palette.all();
        let mut found = all.into_iter().filter(|command| command.title == title);
        let command = found.next().unwrap_or_else(|| panic!("pas de commande « {title} »"));
        assert!(found.next().is_none(), "{title} en double");
        command
    }

    fn color(&self, key: &str) -> String {
        self.colors.borrow()[key].clone()
    }
}

fn origin(key: &str) -> String {
    theme_guard::origin_palette()[key].clone()
}

// ================================================================== coquille

#[test]
fn settings_and_help_sit_at_the_bottom_of_the_rail_and_answer_ctrl_comma_and_ctrl_f1() {
    let bench = Bench::on(PosteSettingsPage::Connection);
    let shell = &bench.post.shell;
    let bottom = shell.utility_navigation.to_vec();
    assert_eq!(bottom.iter().map(|item| item.label).collect::<Vec<_>>(), ["Paramètres", "Aide"]);
    assert_eq!(bottom[0].gesture.get(), shortcut_catalog::display("Ctrl+OemComma"));
    let top = shell.navigation.to_vec();
    assert!(top.iter().all(|item| item.key != "parametres" && item.key != "aide"));

    let shown = || shell.current_screen().unwrap().base().key;
    shell.navigate("antenne");
    press(&bench.post, "Ctrl+OemComma");
    assert_eq!(shown(), "parametres", "Ctrl+, ouvre les Paramètres du poste");
    assert!(bottom[0].is_selected.get());
    shell.navigate("programmation");
    press(&bench.post, "Ctrl+F1");
    assert_eq!(shown(), "aide");
    press(&bench.post, "Escape");
    assert_eq!(shown(), "programmation", "Échap revient a l'ecran d'origine");
    for title in [
        "Aller à : Paramètres",
        "Aller à : Aide",
        "Paramètres : Console de studio",
        "Piges : exporter l'extrait…",
        "Aide : à propos (version, licences)",
    ] {
        bench.command(title);
    }
    let console = bench.command("Paramètres : Console de studio");
    console.command.execute(&console.parameter);
    assert_eq!(shown(), "parametres");
    assert!(bench.screen.is_console());
}

// ================================================================== Paramètres

#[test]
fn every_settings_page_holds_only_this_poste() {
    let bench = Bench::on(PosteSettingsPage::Connection);
    let screen = &bench.screen;
    let labels: Vec<_> = screen.pages.iter().map(|page| page.label).collect();
    assert_eq!(
        labels,
        [
            "Connexion au serveur",
            "Mises à jour",
            "Sorties audio",
            "Micro et voice tracking",
            "Raccourcis",
            "Console de studio",
            "Apparence et accessibilité",
            "Fichiers et diagnostic",
        ]
    );
    assert!(screen.server_admin_hint().contains("administration du serveur"));
    for (number, page) in (1..).zip(&screen.pages) {
        press(&bench.post, &format!("Alt+D{number}"));
        assert_eq!(screen.selected_page.get(), page.page);
        assert!(page.is_selected.get());
        assert_eq!(screen.page_title(), page.label);
    }
    press(&bench.post, "Ctrl+PageDown");
    assert!(screen.is_connection(), "la premiere section suit la derniere");
    press(&bench.post, "Ctrl+PageUp");
    assert!(screen.is_files());

    let settings = screen.settings.get();
    let outputs: Vec<_> = settings.output_devices.iter().map(|device| device.label().to_owned()).collect();
    for label in ["Périphérique par défaut du système", "Sortie studio 1-2 · défaut", "Casque régie"] {
        assert!(outputs.iter().any(|output| output == label), "{label} manque : {outputs:?}");
    }
    assert!(
        settings
            .input_devices
            .iter()
            .any(|device| device.label().starts_with("Micro studio"))
    );
    let lines = screen.shortcut_lines();
    assert!(lines.iter().all(|line| line.row.definition.key != "CycleSkin"));
    assert_eq!(screen.keys, shortcut_catalog::keys_in(ShortcutScope::PosteSettings));
}

#[test]
fn a_shortcut_is_captured_at_the_keypress_saved_in_the_isolated_folder_and_followed_at_once() {
    let bench = Bench::on(PosteSettingsPage::Shortcuts);
    let (post, screen) = (&bench.post, &bench.screen);
    let line = |key: &str| {
        let lines = screen.shortcut_lines();
        lines.into_iter().find(|line| line.row.definition.key == key).unwrap()
    };
    let browser = line("MediaBrowser");
    screen.selected_shortcut.set(Some(browser.clone()));
    press(post, "Return");
    assert!(screen.is_capturing(), "Entrée sur la ligne choisie");
    assert!(screen.capture_text().contains("Médiathèque"));
    let alone = KeyChord::new("LeftCtrl", KeyModifiers::CONTROL);
    assert!(post.shell.current_screen().unwrap().handle_key(&alone, false));
    assert!(screen.is_capturing(), "un modificateur seul : on attend la touche");
    press(post, "Ctrl+Shift+B");
    assert!(!screen.is_capturing());
    assert_eq!(browser.row.gesture.get(), "Ctrl+Shift+B");
    let default = format!("par défaut : {}", shortcut_catalog::display("Ctrl+M"));
    assert_eq!(browser.row.default_text(), default);
    screen.refresh_dirty();
    assert!(screen.is_dirty.get());
    let rail = post.shell.item("parametres").unwrap().screen.clone().unwrap();
    assert_eq!(rail.base().badge.get(), "●");

    // Une touche de cart est reservee : ecrite sur la ligne, l'enregistrement refuse.
    let pfl = line("Pfl");
    run_with(&screen.start_capture_command, pfl.row.clone());
    press(post, "F3");
    assert_eq!(pfl.row.conflict.get(), "Réservée aux carts : F3 déclenche un cart à l'antenne");
    assert!(pfl.row.is_blocking.get());
    let save = || {
        press(post, "Ctrl+S");
        wait_until("l'enregistrement", || !screen.save_command.is_running());
    };
    save();
    assert!(bench.has_error());
    assert!(screen.status_text().contains("Réservée aux carts"));
    assert!(post.config.read(|config| !config.shortcuts.contains_key("MediaBrowser")));
    run(&pfl.row.restore_default_command);
    assert!(reserved(pfl.row.definition, "Ctrl+K").unwrap().starts_with("Réservée au poste"));

    save();
    assert!(!bench.has_error(), "{}", screen.status_text());
    assert!(screen.status_text().contains("Raccourcis appliqués"), "{}", screen.status_text());
    assert_eq!(bench.saved().shortcuts["MediaBrowser"], "Ctrl+Shift+B");
    assert!(!screen.is_dirty.get());
    assert_eq!(rail.base().badge.get(), "");
    // Le poste suit tout de suite : clavier, rail, palette, aide.
    let written = shortcut_catalog::display("Ctrl+Shift+B");
    assert_eq!(post.shell.item("mediatheque").unwrap().gesture.get(), written);
    assert_eq!(bench.command("Aller à : Médiathèque").gesture, written);
    post.shell.navigate("antenne");
    press(post, "Ctrl+Shift+B");
    assert_eq!(post.shell.current_screen().unwrap().base().key, "mediatheque");
    post.shell.open_help();
    let help: Rc<radio_client_presentation::help::HelpScreenViewModel> = post.shell.screen("aide").unwrap();
    assert_eq!(help.selected.get().key, "mediatheque");
    let antenna = help.sections().into_iter().find(|section| section.key == "antenne").unwrap();
    run_with(&help.select_command, antenna);
    assert!(
        help.selected
            .get()
            .rows
            .iter()
            .any(|row| *row.gesture == *written && row.note == default)
    );
}

#[test]
fn unsaved_settings_are_named_at_close_and_revert_asks_in_the_window() {
    let bench = Bench::on(PosteSettingsPage::Connection);
    let (post, screen) = (&bench.post, &bench.screen);
    screen.settings.get().client_name.set("STUDIO-2");
    post.shell.navigate("antenne");
    let rail = post.shell.item("parametres").unwrap().screen.clone().unwrap();
    assert_eq!(rail.base().badge.get(), "●");
    let closing = post.shell.confirm_close();
    let answer = Rc::new(RefCell::new(None));
    let store = answer.clone();
    radio_client_presentation::abstractions::start(async move {
        let answer = closing.await;
        store.replace(Some(answer));
    });
    post.tick(2);
    let dialog = post.dialogs.current.get().unwrap();
    assert_eq!(dialog.request.safe_choice, "Continuer l'édition");
    assert_eq!(post.answer(false), "Quitter sans enregistrer les paramètres ?");
    wait_until("la reponse", || answer.borrow().is_some());
    assert_eq!(*answer.borrow(), Some(false));
    assert_eq!(post.shell.current_screen().unwrap().base().key, "parametres");

    run(&screen.revert_command);
    assert_eq!(post.answer(true), "Abandonner les modifications de ce poste ?");
    wait_until("l'abandon", || !screen.revert_command.is_running());
    assert_eq!(screen.settings.get().client_name.get(), "STUDIO-1");
    assert!(!screen.is_dirty.get());
    flush_disk();
    assert!(!post.data_dir.join("client.json").exists(), "rien n'a ete enregistre");
}

#[test]
fn console_rules_are_assigned_tested_and_saved_in_the_isolated_folder() {
    let bench = Bench::on(PosteSettingsPage::Console);
    let (post, screen) = (&bench.post, &bench.screen);
    let console = screen.console();
    assert!(console.has_service());
    console.selected_driver.set(ConsoleDriverOption::of(ConsoleDriver::DhdRm2200d));
    console.host.set("192.0.2.50");
    run(&console.connect_command);
    wait_until("la console", || console.is_connected());
    assert_eq!(post.links.borrow().len(), 1);
    assert!(console.connection_text().starts_with("Connectée"));

    run(&console.add_rule_command);
    let rule = console.selected_rule.get().unwrap();
    assert_eq!(rule.label.get(), "Fader 1 ouvert");
    rule.action.set(ConsoleActionOption::of(ConsoleActionKind::DeckAPlay));
    run_with(&console.test_command, rule);
    let status = console.status.get();
    assert!(status.starts_with("Console (test) : « Fader 1 ouvert »"), "{status}");
    assert!(status.contains("ignoré en AUTO") && status.contains("Deck A : PLAY"), "{status}");
    run(&console.add_rule_command);
    assert_eq!(console.selected_rule.get().unwrap().channel(), Some(2), "le premier fader libre");

    finish(&screen.save_command);
    assert!(!bench.has_error(), "{}", screen.status_text());
    flush_disk();
    let saved = std::fs::read_to_string(post.data_dir.join("console.json")).unwrap();
    assert!(saved.contains("192.0.2.50") && saved.contains("Fader 1 ouvert"));
    wait_until("la bande d'etat", || {
        post.tick(1);
        post.main().console_label.get().as_deref() == Some("CONSOLE OK")
    });
    assert_eq!(post.console.mapping().rules.len(), 2);

    // Supprimer une regle : confirmation dans la fenetre qui la nomme.
    run(&console.remove_rule_command);
    assert_eq!(post.answer(false), "Supprimer la règle « Fader 2 ouvert » ?");
    assert_eq!(console.rules.len(), 2);
}

#[test]
fn audio_test_and_motion_preference_say_what_happens_on_this_poste() {
    let bench = Bench::on(PosteSettingsPage::Audio);
    let screen = &bench.screen;
    let settings = screen.settings.get();
    let pfl = settings.buses.iter().find(|bus| bus.kind == BusKind::Pfl).unwrap().clone();
    finish(&pfl.test_command);
    let said = pfl.test_status.get();
    assert!(said.starts_with("Échec : aucune sortie audio pilotable"), "{said}");
    let headphones = pfl.devices.iter().find(|device| device.id.as_deref() == Some("out-2")).cloned();
    pfl.device.set(headphones.unwrap());

    screen.selected_page.set(PosteSettingsPage::Appearance);
    assert!(screen.system_motion_text().starts_with("Le système demande déjà de réduire"));
    settings.reduce_motion.set(true);
    finish(&screen.save_command);
    assert!(!bench.has_error(), "{}", screen.status_text());
    assert_eq!(*bench.motion.borrow(), [true]);
    let status = screen.status_text();
    assert!(status.contains("Animations réduites"), "{status}");
    assert!(
        status.contains("Pré-écoute (PFL) : prise en compte au prochain lancement"),
        "{status}"
    );
    let saved = bench.saved();
    assert!(saved.reduce_motion);
    assert_eq!(saved.pfl.device_id.as_deref(), Some("out-2"));
}

// ================================================================== theme sur mesure

fn themes() -> (Bench, Rc<ThemeDesignerViewModel>) {
    let bench = Bench::on(PosteSettingsPage::Appearance);
    let designer = bench.screen.theme_designer.clone();
    (bench, designer)
}

const NIGHT: &str = "bleu nuit avec des accents orange";
const FIR: &str = "vert sapin avec des accents dorés";

fn ask(theme: &ThemeDesignerViewModel, description: &str) {
    theme.description.set(description);
    assert!(run(&theme.create_command));
}

fn keep(theme: &ThemeDesignerViewModel, name: &str) {
    theme.preview_name.set(name);
    assert!(run(&theme.keep_command));
}

#[test]
fn preview_applies_to_the_whole_post_keep_saves_it_under_a_name_and_it_comes_back_after_a_restart() {
    let (bench, theme) = themes();
    assert!(theme.is_origin_active.get());
    ask(&theme, NIGHT);
    assert!(theme.has_preview.get());
    assert!(!theme.preview_name.get().trim().is_empty());
    assert_eq!(theme.preview_swatches().len(), 6);
    assert_ne!(bench.color("Brush.Layer1"), origin("Brush.Layer1"));
    assert_eq!(bench.color("Brush.OnAir"), origin("Brush.OnAir"), "ON AIR ne change pas");
    assert!(bench.post.config.read(|config| config.theme_presets.is_empty()));
    flush_disk();
    assert!(!bench.post.data_dir.join("client.json").exists(), "rien n'est garde sans accord");

    let previewed = bench.color("Brush.Layer1");
    keep(&theme, "Nuit orange");
    assert!(!theme.has_preview.get());
    assert_eq!(theme.presets.len(), 1);
    assert!(theme.presets.get(0).unwrap().is_active.get());
    assert!(!theme.is_origin_active.get());
    // Le texte n'est vrai qu'une fois les reglages ecrits, sur le fil du disque.
    wait_until("la phrase du theme garde", || theme.status_text.get().contains("Nuit orange"));
    assert_eq!(bench.color("Brush.Layer1"), previewed);
    bench.screen.refresh_dirty();
    assert!(!bench.screen.is_dirty.get(), "un thème gardé est déjà enregistré");

    let reloaded = bench.saved();
    assert_eq!(reloaded.theme_presets.len(), 1);
    let preset = &reloaded.theme_presets[0];
    assert_eq!(preset.name, "Nuit orange");
    assert!(preset.description.as_ref().unwrap().contains("bleu nuit"));
    assert_eq!(reloaded.active_theme_id.as_ref(), Some(&preset.id));
    let palette = client_themes::active(&reloaded).unwrap().unwrap();
    assert_eq!(palette["Brush.Layer1"], previewed);

    run(&theme.use_origin_command);
    assert_eq!(bench.color("Brush.Layer1"), origin("Brush.Layer1"));
}

#[test]
fn cancel_restores_exactly_the_state_before_the_preview_even_a_kept_theme() {
    let (bench, theme) = themes();
    ask(&theme, NIGHT);
    run(&theme.discard_preview_command);
    assert!(!theme.has_preview.get());
    assert_eq!(bench.color("Brush.Layer1"), origin("Brush.Layer1"));
    assert!(theme.presets.is_empty());

    ask(&theme, FIR);
    keep(&theme, "Sapin");
    let kept = bench.color("Brush.Layer1");
    ask(&theme, "violet");
    assert_ne!(bench.color("Brush.Layer1"), kept);
    run(&theme.discard_preview_command);
    assert_eq!(bench.color("Brush.Layer1"), kept, "retour au thème gardé");
}

#[test]
fn a_description_without_a_known_color_is_written_and_changes_nothing() {
    let (bench, theme) = themes();
    assert!(!can(&theme.create_command), "rien a composer");
    ask(&theme, "les couleurs de ma radio");
    assert!(!theme.has_preview.get());
    let error = theme.error_text.get();
    assert!(error.contains("Aucune couleur reconnue") && error.contains("turquoise"), "{error}");
    assert_eq!(bench.color("Brush.Layer1"), origin("Brush.Layer1"));

    ask(&theme, "turquoise");
    assert!(!theme.has_error(), "l'erreur précédente s'efface");
    assert!(theme.has_preview.get());
}

#[test]
fn saved_themes_can_be_reselected_and_deleted_and_origin_is_always_reachable() {
    let (bench, theme) = themes();
    ask(&theme, FIR);
    keep(&theme, "Sapin");
    let fir = bench.color("Brush.Layer1");
    ask(&theme, NIGHT);
    keep(&theme, "Sapin");
    let presets = theme.presets.to_vec();
    let names: Vec<_> = presets.iter().map(|preset| preset.name()).collect();
    assert_eq!(names, ["Sapin", "Sapin (2)"]);
    let night = bench.color("Brush.Layer1");
    assert_ne!(night, fir);
    let choose = |index: usize| {
        let item = theme.presets.get(index).unwrap();
        run_with(&item.use_command, item.clone());
        theme.presets.get(index).unwrap()
    };
    assert!(choose(0).is_active.get());
    assert_eq!(bench.color("Brush.Layer1"), fir);
    assert!(!theme.presets.get(1).unwrap().is_active.get());

    // Le retour au theme d'origine marche depuis la palette, pendant un apercu.
    let back = bench.command("Revenir au thème d'origine");
    ask(&theme, "violet");
    back.command.execute(&back.parameter);
    assert!(!theme.has_preview.get());
    assert!(theme.is_origin_active.get());
    assert_eq!(bench.color("Brush.Layer1"), origin("Brush.Layer1"));
    let saved = bench.saved();
    assert_eq!(saved.active_theme_id, None);
    assert_eq!(saved.theme_presets.len(), 2, "les thèmes restent enregistrés");

    // Supprimer le theme actif revient au thème d'origine, apres confirmation.
    let item = choose(1);
    assert_eq!(bench.color("Brush.Layer1"), night);
    let delete = |confirm: bool| {
        run_with(&item.delete_command, item.clone());
        bench.post.answer(confirm);
        wait_until("la suppression", || !item.delete_command.is_running());
    };
    delete(false);
    assert_eq!(theme.presets.len(), 2, "refusé : rien n'est supprimé");
    delete(true);
    assert_eq!(theme.presets.len(), 1);
    assert!(theme.is_origin_active.get());
    assert_eq!(bench.color("Brush.Layer1"), origin("Brush.Layer1"));
    assert_eq!(bench.saved().theme_presets.len(), 1);
}

#[test]
fn an_unreadable_preset_is_refused_when_chosen_and_the_screen_says_it_at_startup() {
    let (bench, theme) = themes();
    ask(&theme, NIGHT);
    keep(&theme, "Nuit");
    run(&theme.use_origin_command);
    let config = bench.post.config.clone();
    config.update(|config| {
        let colors = &mut config.theme_presets[0].colors;
        colors["Brush.Text.Primary"] = colors["Brush.Bg"].clone();
    });
    let reopen = || {
        ThemeDesignerViewModel::new(
            config.clone(),
            Rc::new(StubDialogService::default()),
            None,
            Rc::new(DateTime::utc_now),
        )
    };
    let theme = reopen();
    assert!(!theme.has_error());
    let item = theme.presets.get(0).unwrap();
    run_with(&item.use_command, item.clone());
    assert!(theme.error_text.get().contains("n'est pas lisible"));
    assert_eq!(config.read(|config| config.active_theme_id.clone()), None);

    config.update(|config| config.active_theme_id = Some(item.preset.id.clone()));
    assert!(reopen().error_text.get().contains("n'est pas lisible"));
}

#[test]
fn saving_the_settings_keeps_the_themes() {
    let (bench, theme) = themes();
    ask(&theme, NIGHT);
    keep(&theme, "Nuit");
    bench.screen.settings.get().client_name.set("STUDIO-2");
    finish(&bench.screen.save_command);
    let saved = bench.saved();
    assert_eq!(saved.client_name, "STUDIO-2");
    assert_eq!(saved.theme_presets.len(), 1);
    assert_eq!(saved.active_theme_id, Some(saved.theme_presets[0].id.clone()));
}

#[test]
fn every_role_can_compose_a_theme() {
    let bench = Bench::open(Some(UserRole::Observer), PosteSettingsPage::Appearance);
    let theme = bench.screen.theme_designer.clone();
    ask(&theme, NIGHT);
    assert!(theme.has_preview.get());
}

/// Un post ferme ne laisse rien vivre, meme avec un apercu, une capture et une ecoute de console en cours.
#[test]
fn a_closed_post_lets_its_settings_go() {
    let weak = {
        let bench = Bench::on(PosteSettingsPage::Shortcuts);
        ask(&bench.screen.theme_designer, NIGHT);
        run_with(&bench.screen.start_capture_command, bench.screen.shortcut_lines()[0].row.clone());
        let settings = bench.screen.settings.get();
        let console = bench.screen.console();
        run(&console.add_rule_command);
        let weak = (
            Rc::downgrade(&bench.screen),
            Rc::downgrade(&settings),
            Rc::downgrade(&console),
            Rc::downgrade(&bench.screen.theme_designer),
        );
        bench.post.close();
        weak
    };
    wait(async {});
    assert!(weak.0.upgrade().is_none(), "l'ecran");
    assert!(weak.1.upgrade().is_none(), "le brouillon");
    assert!(weak.2.upgrade().is_none(), "la console");
    assert!(weak.3.upgrade().is_none(), "le theme");
}

#[test]
fn moving_a_volume_leaves_the_settings_screen_clean_and_saving_it_keeps_the_volume() {
    let bench = Bench::on(PosteSettingsPage::Connection);
    let (post, screen) = (&bench.post, &bench.screen);
    screen.refresh_dirty();
    assert!(!screen.is_dirty.get());
    post.shell.antenne.pfl_volume.as_ref().unwrap().set_percent(33.0);
    post.tick(1);
    screen.refresh_dirty();
    assert!(!screen.is_dirty.get(), "ce volume s'enregistre seul");
    assert_eq!(screen.base().badge.get(), "");

    screen.settings.get().client_name.set("STUDIO-2");
    screen.refresh_dirty();
    assert!(screen.is_dirty.get());
    finish(&screen.save_command);
    assert!(!bench.has_error(), "{}", screen.status_text());
    assert_eq!(post.config.read(|config| config.listen_volume.pfl_percent), 33);
    let saved = bench.saved();
    assert_eq!(saved.listen_volume.pfl_percent, 33, "Enregistrer n'efface pas le volume");
    assert_eq!(saved.client_name, "STUDIO-2");
}
