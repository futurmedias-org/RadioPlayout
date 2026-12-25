//! Tous les ecrans du poste. Un ecran qui arrive s'ajoute ici : les liaisons, les fuites et la comparaison avec le client C# s'en servent.

use std::{rc::Rc, sync::Arc};

use chrono::NaiveDateTime;
use radio_client_core::demo_aircheck_store::DemoAircheckStore;
use radio_client_presentation::{
    airchecks::{AircheckScreenOptions, AircheckScreenViewModel},
    editors::{CueEditorScreenViewModel, MixEditorScreenViewModel, VoiceTrackScreenViewModel},
    help::HelpScreenViewModel,
    library::MediaLibraryScreenViewModel,
    local_time::{machine_zone, zone_to_utc},
    programming::{ProgrammingOptions, ProgrammingScreenViewModel},
    services::MediaBrowserSettings,
    settings::{PosteSettingsOptions, PosteSettingsScreenViewModel},
    shell::ScreenModules,
};

pub fn all() -> ScreenModules {
    ScreenModules::default()
        .with("piges", AircheckScreenViewModel::new)
        .with("aide", HelpScreenViewModel::new)
        .with("cue", CueEditorScreenViewModel::new)
        .with("mix", MixEditorScreenViewModel::new)
        .with("voicetrack", VoiceTrackScreenViewModel::new)
        .with("programmation", ProgrammingScreenViewModel::new)
        .with("mediatheque", |site| {
            let settings = MediaBrowserSettings::load(site.data_dir.join("media-browser.json"));
            MediaLibraryScreenViewModel::new(site, Rc::new(settings))
        })
        .with("parametres", |site| {
            PosteSettingsScreenViewModel::new(site, PosteSettingsOptions::default())
        })
}

/// Les memes, a une heure fixe la ou un ecran lit celle de la machine.
pub fn at(now: NaiveDateTime) -> ScreenModules {
    let screens = all().with("programmation", move |site| {
        let options = ProgrammingOptions {
            utc_now: Rc::new(move || zone_to_utc(now, machine_zone())),
            ..ProgrammingOptions::default()
        };
        ProgrammingScreenViewModel::with(site, options)
    });
    screens.with("piges", move |site| {
        let options = AircheckScreenOptions {
            store: Arc::new(DemoAircheckStore::new("DEMO", move || now)),
            utc_now: Rc::new(move || zone_to_utc(now, machine_zone())),
            ..AircheckScreenOptions::of(site)
        };
        AircheckScreenViewModel::with(site, options)
    })
}
