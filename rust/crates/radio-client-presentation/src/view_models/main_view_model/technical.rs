//! Etat technique : une puce quand tout va bien, chaque panne ecrite. Rien n'est cache, seulement replie dans l'infobulle.

use std::rc::Rc;

use radio_audio::TimeSpan;
use radio_contracts::ProcessingState;

use super::{MainViewModel, magnitude, trimmed};
use crate::{services::station_hosting_text, view_models::time_text};

impl MainViewModel {
    pub fn offset_text(&self) -> String {
        time_text::signed(self.offset.get())
    }

    pub fn is_offset_large(&self) -> bool {
        magnitude(self.offset.get()) >= TimeSpan::from_secs(30)
    }

    pub fn database_label(&self) -> &'static str {
        if self.database_connected.get() { "BASE OK" } else { "BASE PERDUE" }
    }

    /// L'antenne de la station ouverte ne tourne pas sur le serveur. Ce n'est pas une panne : la base reste OK, Médiathèque et Programmation fonctionnent.
    pub fn is_air_not_hosted(&self) -> bool {
        self.air_hosting_state.with(Option::is_some)
    }

    pub fn air_hosting_label(&self) -> &'static str {
        if self.is_air_not_hosted() {
            station_hosting_text::chip(self.air_hosting_state.get().as_deref())
        } else {
            ""
        }
    }

    pub fn air_hosting_detail(&self) -> String {
        if !self.is_air_not_hosted() {
            return String::new();
        }
        let words = station_hosting_text::words(self.air_hosting_state.get().as_deref());
        let reason = trimmed(self.air_hosting_reason.get())
            .map(|reason| format!(" : {reason}"))
            .unwrap_or_default();
        let still = station_hosting_text::STILL_AVAILABLE;
        format!("Antenne {words} sur le serveur{reason}. Le serveur répond : ce n'est pas une panne. {still}")
    }

    /// Etat du lien et, relie, si la liaison est chiffree.
    pub fn server_label(&self) -> &'static str {
        if self.is_session_expired.get() {
            "SESSION EXPIRÉE"
        } else if !self.server_connected.get() {
            "SERVEUR PERDU"
        } else if self.is_air_not_hosted() {
            self.air_hosting_label()
        } else {
            match self.server_encrypted.get() {
                Some(true) => "SERVEUR OK · CHIFFRÉ",
                Some(false) => "SERVEUR OK · NON CHIFFRÉ",
                None => "SERVEUR OK",
            }
        }
    }

    pub fn is_server_chip_alert(&self) -> bool {
        self.is_session_expired.get() || !self.server_connected.get() || self.is_air_not_hosted()
    }

    /// Le son des sorties « traité » n'est pas traite en ce moment : bypass voulu, secours automatique ou demarrage.
    pub fn is_processing_alert(&self) -> bool {
        matches!(
            self.processing_state.get(),
            ProcessingState::Bypass | ProcessingState::Failsafe | ProcessingState::Starting
        )
    }

    pub fn processing_label(&self) -> &'static str {
        match self.processing_state.get() {
            ProcessingState::Bypass => "TRAITEMENT : BYPASS",
            ProcessingState::Failsafe => "TRAITEMENT : SECOURS BRUT",
            ProcessingState::Starting => "TRAITEMENT : DÉMARRAGE",
            ProcessingState::Processed => "TRAITÉ",
            _ => "",
        }
    }

    /// Les piges de l'heure ne s'enregistrent pas.
    pub fn is_logger_alert(&self) -> bool {
        self.logger_alert.with(Option::is_some)
    }

    pub fn has_console(&self) -> bool {
        self.console_label.with(Option::is_some)
    }

    /// Serveur, base, encodeurs, logger, traitement et console (quand ils existent) vont bien.
    pub fn is_technical_ok(&self) -> bool {
        !self.is_server_chip_alert()
            && self.database_connected.get()
            && self.encoders.to_vec().iter().all(|e| e.is_connected.get())
            && !self.is_logger_alert()
            && self.audio_alert.with(Option::is_none)
            && !self.is_processing_alert()
            && (!self.has_console() || self.console_connected.get())
    }

    /// La panne du serveur quand il y en a une, sinon le resume quand tout va bien (une liaison en clair reste ecrite).
    pub fn server_chip_text(&self) -> &'static str {
        if self.is_server_chip_alert() {
            self.server_label()
        } else if !self.is_technical_ok() {
            ""
        } else if self.server_encrypted.get() == Some(false) {
            "TECHNIQUE OK · NON CHIFFRÉ"
        } else {
            "TECHNIQUE OK"
        }
    }

    pub fn show_server_chip(&self) -> bool {
        self.is_server_chip_alert() || self.is_technical_ok()
    }

    /// Detail de tous les etats techniques, une ligne chacun.
    pub fn technical_detail(&self) -> String {
        let mut lines = vec![
            if self.is_session_expired.get() {
                "Serveur : session expirée".to_owned()
            } else if !self.server_connected.get() {
                "Serveur : liaison perdue".to_owned()
            } else if self.is_air_not_hosted() {
                let words = station_hosting_text::words(self.air_hosting_state.get().as_deref());
                let reason = trimmed(self.air_hosting_reason.get())
                    .map(|reason| format!(" — {reason}"))
                    .unwrap_or_default();
                format!("Serveur : OK ; antenne {words}{reason}")
            } else {
                match self.server_encrypted.get() {
                    Some(true) => "Serveur : OK, liaison chiffrée",
                    Some(false) => "Serveur : OK, liaison NON chiffrée",
                    None => "Serveur : OK",
                }
                .to_owned()
            },
            if self.database_connected.get() {
                "Base : OK"
            } else {
                "Base : perdue"
            }
            .to_owned(),
        ];
        for e in self.encoders.to_vec() {
            let state = if e.is_connected.get() {
                "OK"
            } else if e.is_stalled.get() {
                "BLOQUÉ"
            } else {
                "coupé"
            };
            lines.push(format!("{} ({}) : {state}", e.name, e.format));
        }
        if let Some(logger) = self.logger_alert.get() {
            lines.push(format!("Logger d'antenne : {logger}"));
        }
        lines.extend(self.audio_alert.get());
        if self.processing_state.get() != ProcessingState::Off {
            let state = match self.processing_state.get() {
                ProcessingState::Processed => "traité",
                ProcessingState::Bypass => "BYPASS (son brut voulu)",
                ProcessingState::Failsafe => "SECOURS BRUT",
                _ => "démarrage (son brut)",
            };
            let detail = trimmed(self.processing_detail.get())
                .map(|detail| format!(" — {detail}"))
                .unwrap_or_default();
            lines.push(format!("Traitement Stereo Tool : {state}{detail}"));
        }
        if let Some(console) = self.console_label.get() {
            let lost = console.replace("CONSOLE", "");
            let state = if self.console_connected.get() {
                "OK".to_owned()
            } else {
                lost.trim_matches([' ', ':']).to_lowercase()
            };
            lines.push(format!("Console : {state}"));
        }
        lines.join("\n")
    }

    // ---- session expiree

    pub fn session_expired_text(&self) -> &'static str {
        "Session expirée : reconnectez-vous pour reprendre la télécommande."
    }

    pub fn session_expired_detail(&self) -> &'static str {
        if self.session_expired_while_on_air.get() {
            "Ce poste continue de jouer l'antenne en studio local ; sans reconnexion, le serveur la reprendra à la fin du bail."
        } else {
            "Plus aucune requête n'est envoyée au serveur : l'antenne continue sur le serveur, ce poste ne la pilote plus."
        }
    }

    /// Ouvre l'ecran de connexion ; `None` en demonstration.
    pub fn set_reconnect_handler(&self, handler: Option<Rc<dyn Fn()>>) {
        self.reconnect.replace(handler);
        self.reconnect_changed.raise();
    }

    pub fn has_reconnect_handler(&self) -> bool {
        self.reconnect_changed.track();
        self.reconnect.borrow().is_some()
    }

    pub(super) fn can_reconnect(&self) -> bool {
        self.is_session_expired.get() && self.has_reconnect_handler()
    }

    pub(super) fn reconnect(&self) {
        let handler = self.reconnect.borrow().clone();
        if let Some(handler) = handler {
            handler();
        }
    }

    // ---- mise a jour du poste

    /// Version telechargee pendant la session : appliquee au prochain lancement, jamais pendant l'antenne.
    pub fn is_update_ready(&self) -> bool {
        self.ready_update_version.with(Option::is_some)
    }

    pub fn update_ready_tooltip(&self) -> String {
        let version = self.ready_update_version.get().unwrap_or_default();
        format!("Mise à jour {version} téléchargée : appliquée au prochain lancement du poste (jamais pendant l'antenne)")
    }
}
