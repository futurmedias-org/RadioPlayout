//! Le programme : lancement, fenetre, sortie.

use std::{process::ExitCode, rc::Rc};

use radio_client_core::client_folders;
use radio_client_presentation::{
    services::client_version,
    shortcuts::shortcut_catalog::{self, ShortcutPlatform},
    static_members,
};
use radio_ui::{ui::Ui, window};

use crate::{
    VERSION,
    assets::EmbeddedAssets,
    composition::app_host::{AppHost, HostOptions},
    design,
    log::{self, Log},
    platform::{system, updates},
    views::{self, shell::desk::Desk},
};

const DEMO_ARGUMENT: &str = "--demo";
/// Police embarquee : aucune police du systeme, le meme rendu sur tous les postes.
const FONT: &str = "avares://Radio.Client.Desktop/Design/Fonts#Inter";

/// Le poste, de son lancement a sa fermeture. `args` : sans le nom du programme.
pub fn run(args: &[String]) -> ExitCode {
    if let Some(dir) = client_folders::from_arguments(args) {
        client_folders::use_dir(dir);
        // Pour ce qui ne connait que la variable : fichiers de la console de studio.
        // SAFETY: rien n'a encore demarre, le programme n'a qu'un fil.
        unsafe { std::env::set_var(client_folders::SETTINGS_DIR_VARIABLE, client_folders::settings_dir()) };
    }
    let log = Log::new(&client_folders::settings_dir());
    client_version::announce(VERSION);
    if let Some(description) = system::description() {
        client_version::announce_system(&description);
    }
    updates::run_hooks(&log);
    if let Some(code) = updates::probe::run(args) {
        return ExitCode::from(code);
    }
    let ended = open(args, &log);
    radio_ui::model::Dispatcher::clear();
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log.write(&format!("Poste non ouvert : {error}"));
            radio_client_presentation::abstractions::flush_disk();
            eprintln!("Poste non ouvert : {error}");
            ExitCode::FAILURE
        }
    }
}

fn open(args: &[String], log: &Log) -> Result<(), String> {
    shortcut_catalog::set_platform(if cfg!(target_os = "macos") {
        ShortcutPlatform::MacOS
    } else {
        ShortcutPlatform::Windows
    });
    log::install_warnings(log);
    enter_apartment();
    let ui = interface()?;
    let host = AppHost::new(HostOptions::new(client_folders::settings_dir(), ui.clone()))?;
    ui.set_reduced_motion(design::system_reduces_motion() || host.config.read(|config| config.reduce_motion));
    design::apply_at_startup(&ui, &host.config, args, log);

    let is_demo = args.iter().any(|arg| arg.eq_ignore_ascii_case(DEMO_ARGUMENT));
    let opened = host.clone();
    let desk: Rc<std::cell::RefCell<Option<Rc<Desk>>>> = Rc::default();
    let kept = desk.clone();
    let ended = window::run(move |windows| {
        let desk = Desk::new(
            ui,
            Rc::new(windows.clone()),
            opened.root.clone(),
            opened.config.clone(),
            opened.log.clone(),
        );
        if let Err(error) = desk.open() {
            opened.log.write(&format!("Fenêtre du poste : {error}"));
            windows.quit();
            return;
        }
        let painted = Rc::downgrade(&desk);
        let redraw = move |(): &()| {
            if let Some(desk) = painted.upgrade() {
                desk.redraw()
            }
        };
        opened.theme_changed.subscribe(redraw).forever();
        opened.start_clock();
        let windows = windows.clone();
        opened.updates.exit_requested.subscribe(move |()| windows.quit()).forever();
        opened.updates.start();
        if is_demo {
            opened.start_demo();
        }
        kept.replace(Some(desk));
    });
    desk.take();
    host.shut_down();
    ended.map_err(|error| error.to_string())
}

/// Les vues, les styles et les polices du poste, prets a ouvrir une fenetre.
pub fn interface() -> Result<Rc<Ui>, String> {
    let folder = |name: &str| format!("avares://Radio.Client.Desktop/{name}");
    let mut ui = Ui::with_application(Rc::new(EmbeddedAssets), FONT, &folder("App.axaml")).map_err(|error| error.to_string())?;
    ui.load_motion(&folder("Design/Styles/Motion.axaml"))
        .map_err(|error| error.to_string())?;
    for views in ["Controls", "Views"] {
        ui.add_views(&folder(views)).map_err(|error| error.to_string())?;
    }
    for (name, value) in static_members() {
        ui.set_member(name, value);
    }
    ui.set_shortcut_text(shortcut_text);
    views::install(&ui);
    Ok(Rc::new(ui))
}

/// Un geste seul (« Échap » → « ⎋ » sous macOS), ou une phrase qui en cite.
fn shortcut_text(text: &str) -> String {
    if shortcut_catalog::parse_keys(text).is_some() {
        shortcut_catalog::display(text)
    } else {
        shortcut_catalog::display_text(text)
    }
}

/// COM en appartement unique, avant l'audio et la fenetre : le glisser-deposer et les pilotes ASIO le demandent.
#[cfg(windows)]
fn enter_apartment() {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    // SAFETY: premier appel du fil principal, qui y reste jusqu'a la fin du programme.
    _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
}

#[cfg(not(windows))]
fn enter_apartment() {}
