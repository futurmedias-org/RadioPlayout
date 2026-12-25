//! Textes du rail et actions de la palette de commandes.

use std::rc::Rc;

use radio_ui::model::Command;

use super::{ADMINISTRATION, MICROPHONE, ShellViewModel};
use crate::{
    shell::{
        PaletteCommand, ScreenRef,
        shortcut_map::{SECTION_CARTS, SECTION_PLAYLIST, SECTION_TRANSPORT},
    },
    shortcuts::shortcut_catalog as catalog,
    view_models::transport_lock,
};

const NAVIGATION: &str = "Navigation";
const EDITORS: &str = "Éditeurs";

/// Cle du catalogue de chaque ecran qui a un raccourci.
fn shortcut_of(key: &str) -> Option<&'static str> {
    Some(match key {
        "programmation" => "LogEditor",
        "mediatheque" => "MediaBrowser",
        "piges" => "Airchecks",
        "cue" => "CueEditor",
        "mix" => "MixEditor",
        "voicetrack" => "VoiceTrack",
        "parametres" => "Settings",
        "cartoucheur" => "Cartwall",
        _ => return None,
    })
}

impl ShellViewModel {
    /// Geste ecrit d'une cle du catalogue ; vide s'il n'y en a pas.
    fn written_gesture(&self, key: &str) -> String {
        let shortcuts = self.shortcuts.borrow().clone();
        shortcuts.iter().find(|s| s.key == key).map(|s| s.display()).unwrap_or_default()
    }

    /// Gestes et infobulles du rail, d'apres les raccourcis effectifs.
    pub(super) fn refresh_navigation_text(&self) {
        for item in self.items() {
            if let Some(key) = shortcut_of(item.key) {
                item.gesture.set(self.written_gesture(key));
            }
            let gesture = item.gesture.get();
            item.tool_tip.set(match item.key {
                "cue" => format!("Éditeur de cue ({gesture} sur une ligne de la playlist ou de la médiathèque)"),
                "mix" => format!("Éditeur de mix ({gesture} : la transition entre la ligne choisie et la suivante)"),
                "voicetrack" => format!("Voice track ({gesture} : entre la ligne choisie et la suivante ; pendant une ligne par son menu)"),
                "parametres" => format!("Paramètres de ce poste ({gesture}) : connexion, audio, micro, raccourcis, console, apparence"),
                "aide" => format!("Aide : les touches de chaque écran, à propos ({gesture} : sur l'écran courant)"),
                "cartoucheur" => format!(
                    "Cartoucheur ({gesture}) : remplir et jouer les carts en grand, détachable. F1 à F9, F11 et {} à {} jouent aussi depuis l'Antenne",
                    catalog::display("Shift+F1"),
                    catalog::display("Shift+F12")
                ),
                ADMINISTRATION if !self.session.can_open_admin() => {
                    "Votre compte n'a rien à y régler : les droits s'accordent dans l'administration web".to_owned()
                }
                ADMINISTRATION => match self.admin_uri() {
                    None => "Administration : disponible quand le poste est relié à un serveur (pas en démonstration)".to_owned(),
                    Some(uri) => format!("Ouvre {uri} dans le navigateur"),
                },
                _ if gesture.is_empty() => item.label.to_owned(),
                _ => format!("{} ({gesture})", item.label),
            });
        }
    }

    pub(super) fn build_palette(&self) {
        let add = |command: PaletteCommand| self.palette.register(command);
        self.add_navigation(&add);
        self.add_shortcuts(&add);
        self.add_editors(&add);
        // Chaque ecran dit ses propres actions, dans cet ordre de sections.
        for key in ["programmation", "piges", "parametres", "aide", "mediatheque"] {
            self.screen_of(key).into_iter().flat_map(|screen| screen.palette()).for_each(add);
        }
    }

    fn add_navigation(&self, add: &impl Fn(PaletteCommand)) {
        for item in self.items().iter().filter(|item| !item.is_external()) {
            let keywords = match item.key {
                "parametres" => "écran ouvrir réglages options préférences poste audio micro raccourcis console",
                "aide" => "écran ouvrir touches raccourcis clavier à propos version licences",
                "piges" => "écran ouvrir enregistrement écouter télécharger extrait",
                "cartoucheur" => "écran ouvrir cartwall carts jingles remplir second écran",
                _ => "écran ouvrir",
            };
            add(PaletteCommand::new(
                format!("Aller à : {}", item.label),
                NAVIGATION,
                item.icon_key,
                self.navigate_command.clone(),
            )
            .gesture(item.gesture.get())
            .parameter(item.key)
            .keywords(keywords));
        }
        add(PaletteCommand::new(
            "Ouvrir l'administration (navigateur)",
            NAVIGATION,
            "Icon.shield-check",
            self.open_admin_command.clone(),
        )
        .keywords("admin comptes serveur web"));
        add(PaletteCommand::new(
            "Détacher cet écran vers le second écran",
            NAVIGATION,
            "Icon.monitor",
            self.detach_current_command.clone(),
        )
        .keywords("fenêtre séparer moniteur écran double déplacer"));
        let screens: Vec<ScreenRef> = self.items().iter().filter_map(|item| item.screen.clone()).collect();
        screens.iter().flat_map(|screen| screen.navigation_palette()).for_each(add);
        if let Some(antenna) = self.antenna() {
            for chip in antenna.all.get().iter().filter(|chip| !chip.is_current) {
                add(PaletteCommand::new(
                    format!("Passer sur la station {}", chip.name()),
                    NAVIGATION,
                    "Icon.radio",
                    chip.open.clone(),
                )
                .keywords(format!("station antenne changer {}", chip.code())));
            }
            if antenna.has_choice() {
                add(PaletteCommand::new(
                    "Changer l'ordre des stations",
                    NAVIGATION,
                    "Icon.list-start",
                    antenna.open_order_settings_command.clone(),
                )
                .keywords("stations ordre ranger trier préférée première favori barre de titre"));
            }
            if antenna.can_choose_mode() {
                add(PaletteCommand::new(
                    "Passer en studio local",
                    NAVIGATION,
                    "Icon.radio-tower",
                    antenna.use_studio_command.clone(),
                )
                .keywords("mode prendre antenne carte son poste"));
                add(PaletteCommand::new(
                    "Passer en télécommande",
                    NAVIGATION,
                    "Icon.radio-tower",
                    antenna.use_remote_command.clone(),
                )
                .keywords("mode rendre antenne serveur"));
            }
            if antenna.can_sign_out() {
                add(
                    PaletteCommand::new("Se déconnecter", NAVIGATION, "Icon.log-out", antenna.sign_out_command.clone())
                        .keywords("déconnexion quitter session compte changer fermer oublier rester connecté"),
                );
            }
        }
        if self.session.server.enter_code.is_some() {
            add(PaletteCommand::new(
                "Saisir le code de votre téléphone",
                NAVIGATION,
                "Icon.key-round",
                self.enter_code_command.clone(),
            )
            .keywords("code téléphone appli sécurité double authentification totp"));
        }
    }

    fn add_shortcuts(&self, add: &impl Fn(PaletteCommand)) {
        let main = &self.session.main;
        let locked = || {
            let main = Rc::downgrade(main);
            move || {
                main.upgrade()
                    .is_some_and(|main| main.is_transport_locked())
                    .then(transport_lock::hint)
            }
        };
        let shortcuts = self.shortcuts.borrow().clone();
        for shortcut in shortcuts.iter().filter(|s| s.section != SECTION_CARTS) {
            let is_mic = shortcut.key == MICROPHONE;
            let mut action = PaletteCommand::new(
                &shortcut.label,
                shortcut.section,
                icon_of(&shortcut.label),
                shortcut.command.clone(),
            )
            .gesture(shortcut.display())
            .parameter(&shortcut.parameter);
            if is_mic {
                action = action.keywords("micro voix parler pause");
            }
            if is_mic || shortcut.is_transport {
                action = action.locked(locked());
            }
            add(action);
        }
        let action = |title: &str, section: &str, icon: &str, command: &Command| PaletteCommand::new(title, section, icon, command.clone());
        add(action(
            "PAUSE / REPRENDRE l'antenne",
            SECTION_TRANSPORT,
            "Icon.pause",
            &main.toggle_pause_command,
        )
        .keywords("pause reprise")
        .locked(locked()));
        let carts = &main.cartwall;
        add(action("Arrêter tous les carts", SECTION_CARTS, "Icon.square", &carts.stop_all_command).keywords("cartoucheur cartwall stop"));
        add(action(
            "Cartoucheur : mode SOLO",
            SECTION_CARTS,
            "Icon.layout-grid",
            &carts.set_solo_command,
        ));
        add(action(
            "Cartoucheur : mode MIX",
            SECTION_CARTS,
            "Icon.layout-grid",
            &carts.set_mix_command,
        ));
        for shortcut in shortcuts.iter().filter(|s| s.section == SECTION_CARTS) {
            add(PaletteCommand::new(
                format!("Déclencher le {}", shortcut.label.to_lowercase()),
                SECTION_CARTS,
                "Icon.zap",
                shortcut.command.clone(),
            )
            .gesture(shortcut.display())
            .parameter(&shortcut.parameter)
            .keywords("cart jingle"));
        }
        add(action(
            "Retirer les éléments joués",
            SECTION_PLAYLIST,
            "Icon.list",
            &main.clear_played_command,
        )
        .keywords("nettoyer historique"));
        add(action(
            "Vider la playlist (ce qui reste à venir)",
            SECTION_PLAYLIST,
            "Icon.trash-2",
            &main.clear_pending_command,
        )
        .keywords("effacer"));
        add(action(
            "Charger l'heure suivante",
            SECTION_PLAYLIST,
            "Icon.calendar-clock",
            &main.load_next_hour_command,
        )
        .keywords("log heure"));
    }

    /// Les variantes du voice track sur la ligne choisie de la playlist.
    fn add_editors(&self, add: &impl Fn(PaletteCommand)) {
        let main = &self.session.main;
        let voice = |title: &str, command: &Command, keywords: &str| {
            add(PaletteCommand::new(title, EDITORS, "Icon.mic", command.clone()).keywords(keywords));
        };
        voice(
            "Voice track entre la ligne choisie et la suivante",
            &main.open_voice_track_between_command,
            "vt voix prise enregistrer",
        );
        voice(
            "Voice track avant la ligne choisie",
            &main.open_voice_track_before_command,
            "vt voix prise",
        );
        voice(
            "Voice track après la ligne choisie",
            &main.open_voice_track_after_command,
            "vt voix prise",
        );
        voice(
            "Voice track pendant la ligne choisie (voix posée)",
            &main.open_voice_over_command,
            "vt voix posee pendant baisse",
        );
    }
}

fn icon_of(label: &str) -> &'static str {
    match label {
        "PLAY NEXT" => "Icon.skip-forward",
        "FADE" => "Icon.trending-down",
        "STOP" => "Icon.square",
        "ON (jouer maintenant)" => "Icon.circle-play",
        "PFL (pré-écoute)" => "Icon.headphones",
        "MICRO (ouvrir ou fermer)" => "Icon.mic",
        "Mode AUTO" | "Mode ASSIST" | "Mode LIVE" => "Icon.gauge",
        "Retirer" => "Icon.trash-2",
        "Recycler" => "Icon.repeat",
        "Monter la ligne" => "Icon.arrow-up",
        "Descendre la ligne" => "Icon.arrow-down",
        "Jouer ensuite" => "Icon.corner-down-right",
        "Médiathèque" => "Icon.library-big",
        "Programmation" => "Icon.calendar-clock",
        "Piges" => "Icon.archive",
        "Paramètres" => "Icon.settings",
        "Voice track" => "Icon.mic",
        "Éditeur de cue" => "Icon.audio-waveform",
        "Éditeur de mix" => "Icon.blend",
        _ => "Icon.command",
    }
}
