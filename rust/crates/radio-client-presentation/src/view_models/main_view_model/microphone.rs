//! Micro a l'antenne : studio local, ou simule en demonstration.

use std::{rc::Rc, sync::Arc};

use radio_audio::TimeSpan;
use radio_client_core::live_microphone::LiveMicrophone;

use super::MainViewModel;
use crate::{
    abstractions::{blocking, start},
    shortcuts::shortcut_catalog,
    view_models::transport_lock,
};

pub(super) const FLOOR_DB: f64 = -60.0;

pub(super) fn default_gesture() -> String {
    let microphone = shortcut_catalog::ALL.iter().find(|d| d.key == "Microphone");
    microphone.map(|d| d.default_gesture.to_owned()).unwrap_or_default()
}

impl MainViewModel {
    /// Phrase du bouton grise en mode relie au serveur.
    pub const MIC_SERVER_AIR_TEXT: &str = "Antenne sur le serveur : le micro passe par la console";

    /// Micro du poste pour l'antenne : l'entree reelle en studio local, jamais le PFL ; un micro simule en demonstration. `None` : aucun, le bouton est grise.
    pub fn microphone(&self) -> Option<Arc<dyn LiveMicrophone>> {
        self.microphone_changed.track();
        self.microphone.borrow().clone()
    }

    pub fn set_microphone(&self, microphone: Option<Arc<dyn LiveMicrophone>>) {
        let same = match (&*self.microphone.borrow(), &microphone) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        let old = self.microphone.replace(microphone);
        if let Some(old) = old.filter(|old| old.is_open()) {
            old.close();
        }
        self.microphone_changed.raise();
        self.mic_opened_by_pause.set(false);
        self.is_mic_open.set(false);
        self.refresh_microphone_description();
        self.refresh_mic();
    }

    /// Relit le nom de l'entree, apres un changement dans les Paramètres.
    pub fn refresh_microphone_description(&self) {
        let Some((mic, this)) = self.microphone().zip(self.me()) else {
            return;
        };
        if mic.is_simulated() {
            self.microphone_description.set(mic.description());
            return;
        }
        // Le micro peut etre en train d'ouvrir son entree, verrou pris.
        start(async move {
            if let Some(description) = blocking(move || mic.description()).await {
                this.microphone_description.set(description);
            }
        });
    }

    /// L'antenne est generee par le serveur (telecommande, ou studio local qui n'a pas l'antenne) : le micro passe par la console.
    pub fn is_mic_on_server_air(&self) -> bool {
        self.air().is_some_and(|air| !air.can_set_gain())
    }

    /// Ce poste peut mettre son micro a l'antenne : il a un micro, tient l'antenne, et c'est lui qui la joue.
    pub fn can_use_mic(&self) -> bool {
        self.microphone().is_some() && self.has_control.get() && !self.is_mic_on_server_air()
    }

    pub fn is_mic_simulated(&self) -> bool {
        self.microphone().is_some_and(|mic| mic.is_simulated())
    }

    /// Raison pour laquelle le micro ne s'ouvre pas d'ici (vide quand il peut s'ouvrir).
    pub fn mic_unavailable_text(&self) -> &'static str {
        if self.can_use_mic() {
            ""
        } else if self.is_mic_on_server_air() {
            Self::MIC_SERVER_AIR_TEXT
        } else if self.microphone().is_none() {
            "Micro à l'antenne : disponible en studio local, dans le nouveau poste d'antenne"
        } else {
            "Micro à l'antenne : ce poste ne tient pas l'antenne"
        }
    }

    pub fn show_mic_server_hint(&self) -> bool {
        self.is_mic_on_server_air()
    }

    pub fn mic_label(&self) -> &'static str {
        if self.is_mic_open.get() { "MICRO OUVERT" } else { "MICRO" }
    }

    pub fn mic_icon_key(&self) -> &'static str {
        if self.is_mic_open.get() { "Icon.mic" } else { "Icon.mic-off" }
    }

    /// Seconde ligne du bouton : « micro simulé », « par la console » quand le serveur joue, sinon la touche.
    pub fn mic_hint(&self) -> String {
        if self.is_mic_on_server_air() {
            "par la console".to_owned()
        } else if self.microphone().is_none() {
            "indisponible".to_owned()
        } else if self.is_mic_simulated() {
            "micro simulé".to_owned()
        } else {
            shortcut_catalog::display(&self.mic_key_gesture.get())
        }
    }

    pub fn mic_tool_tip(&self) -> String {
        if !self.can_use_mic() {
            return self.mic_unavailable_text().to_owned();
        }
        if self.is_transport_locked() {
            return transport_lock::hint();
        }
        let action = if self.is_mic_open.get() {
            "Fermer le micro"
        } else {
            "Ouvrir le micro à l'antenne"
        };
        let what = if self.is_mic_simulated() {
            " (micro simulé : rien ne part à l'antenne)".to_owned()
        } else {
            format!(" ({})", self.microphone_description.get())
        };
        format!(
            "{action}{what} — {} ; en LIVE, PAUSE l'ouvre aussi",
            shortcut_catalog::display(&self.mic_key_gesture.get())
        )
    }

    /// Bouton et touche MICRO : ouvre ou ferme le micro a l'antenne. En AUTO, ou quand le serveur joue l'antenne, rien ne s'ouvre et la raison s'ecrit.
    pub(super) fn toggle_mic(&self) {
        if self.refused_in_auto() {
            return;
        }
        if !self.can_use_mic() {
            self.last_info.set(self.mic_unavailable_text());
            return;
        }
        // Second appui pendant que l'entree s'ouvre : elle se refermera aussitot prete.
        if self.microphone_opening.get() {
            self.microphone_cancelled.set(true);
            return;
        }
        if self.is_mic_open.get() {
            self.close_mic();
            self.mic_opened_by_pause.set(false);
            self.last_info.set("Micro fermé");
            return;
        }
        let Some(this) = self.me() else { return };
        start(async move {
            if this.open_mic().await {
                // A la main : la reprise n'y touche plus.
                this.mic_opened_by_pause.set(false);
                this.last_info.set(if this.is_mic_simulated() {
                    "Micro ouvert (micro simulé)"
                } else {
                    "Micro ouvert à l'antenne"
                });
            }
        });
    }

    /// Ouvre le micro ; faux, et la raison ecrite, si l'entree refuse de s'ouvrir.
    pub(super) async fn open_mic(self: &Rc<Self>) -> bool {
        let Some(mic) = self.microphone() else { return false };
        if self.microphone_opening.get() {
            return false;
        }
        if !mic.is_open() {
            let refusal = if mic.is_simulated() {
                mic.open()
            } else {
                // Ouvrir l'entree peut prendre un moment : hors du fil de l'interface.
                self.microphone_opening.set(true);
                self.microphone_cancelled.set(false);
                let opened = mic.clone();
                let answer = blocking(move || opened.open()).await;
                self.microphone_opening.set(false);
                answer.unwrap_or_else(|| Some("ouverture interrompue".to_owned()))
            };
            if let Some(refusal) = refusal {
                self.last_info.set(format!("Micro impossible à ouvrir : {refusal}"));
                return false;
            }
        }
        // Pendant l'ouverture, le micro a pu changer, ou ce poste perdre l'antenne.
        let is_same = self.microphone().is_some_and(|now| Arc::ptr_eq(&now, &mic));
        if !is_same || !self.can_use_mic() || self.is_transport_locked() || self.microphone_cancelled.replace(false) {
            mic.close();
            return false;
        }
        self.is_mic_open.set(mic.is_open());
        true
    }

    pub(super) fn close_mic(&self) {
        if let Some(mic) = self.microphone() {
            mic.close();
        }
        self.is_mic_open.set(false);
        self.mic_shown_db.set(FLOOR_DB);
        self.mic_level_db.set(FLOOR_DB);
    }

    /// Disponibilite du micro recalculee (controleur, verrou, mode) ; un micro qui ne peut plus partir a l'antenne se ferme.
    pub(super) fn refresh_mic(&self) {
        let can = self.can_use_mic();
        if self.is_mic_open.get() && !can {
            self.close_mic();
            self.mic_opened_by_pause.set(false);
            self.last_info.set(if self.is_mic_on_server_air() {
                "Micro fermé : l'antenne est repassée au serveur"
            } else {
                "Micro fermé : ce poste ne tient plus l'antenne"
            });
        }
        self.last_can_use_mic.set(can);
    }

    /// Petit vumetre du voyant : crete du micro a chaque tic, retombee de 30 dB/s.
    pub(super) fn tick_mic(&self, delta: TimeSpan) {
        if self.can_use_mic() != self.last_can_use_mic.get() {
            // L'antenne a change de mains sans que la fenetre en soit prevenue.
            self.air_changed.raise();
            self.refresh_mic();
        }
        let Some(mic) = self.microphone().filter(|_| self.is_mic_open.get()) else {
            return;
        };
        let peak = Some(mic.take_peak_dbfs()).filter(|p| p.is_finite()).unwrap_or(FLOOR_DB);
        let fallen = self.mic_shown_db.get() - 30.0 * delta.total_seconds().max(0.0);
        let shown = peak.max(fallen).max(FLOOR_DB);
        self.mic_shown_db.set(shown);
        if (shown - self.mic_level_db.get()).abs() > 0.05 {
            self.mic_level_db.set(shown);
        }
    }
}
