use std::{fmt, rc::Rc};

use radio_contracts::ProcessingState;
use radio_ui::bindable;

use super::Severity;
use crate::{
    services::station_hosting_text,
    view_models::{EncoderStatusViewModel, MainViewModel},
};

/// Une puce de la bande d'etat : libelle ecrit, jamais la couleur seule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusChip {
    pub key: String,
    pub label: String,
    pub severity: Severity,
    pub icon_key: &'static str,
    /// Infobulle.
    pub detail: String,
}

bindable!(record StatusChip { key, label, severity, icon_key, detail });

impl StatusChip {
    fn new(
        key: impl Into<String>,
        label: impl Into<String>,
        severity: Severity,
        icon_key: &'static str,
        detail: impl Into<String>,
    ) -> Rc<Self> {
        Rc::new(Self {
            key: key.into(),
            label: label.into(),
            severity,
            icon_key,
            detail: detail.into(),
        })
    }
}

/// Bande d'etat technique en bas de la coquille. Tout se lit dans [`MainViewModel`] : les puces se recalculent quand il change. Une puce en ordre reste
/// discrete, une panne passe en ambre ou en rouge-rose.
pub struct StatusBandViewModel {
    main: Rc<MainViewModel>,
    is_demo: bool,
}

bindable!(StatusBandViewModel { fn chips, fn alert_count, fn summary_text, fn summary_severity, fn technical_detail });

impl fmt::Debug for StatusBandViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StatusBandViewModel({})", self.summary_text())
    }
}

impl StatusBandViewModel {
    pub fn new(main: Rc<MainViewModel>, is_demo: bool) -> Rc<Self> {
        Rc::new(Self { main, is_demo })
    }

    /// Puces en alerte (ambre ou rouge-rose).
    pub fn alert_count(&self) -> i32 {
        self.chips()
            .iter()
            .filter(|chip| matches!(chip.severity, Severity::Warning | Severity::Error))
            .count() as i32
    }

    pub fn summary_text(&self) -> String {
        match self.alert_count() {
            0 => "TECHNIQUE OK".to_owned(),
            1 => "1 ALERTE TECHNIQUE".to_owned(),
            n => format!("{n} ALERTES TECHNIQUES"),
        }
    }

    pub fn summary_severity(&self) -> Severity {
        let chips = self.chips();
        let any = |severity| chips.iter().any(|chip| chip.severity == severity);
        if any(Severity::Error) {
            Severity::Error
        } else if any(Severity::Warning) {
            Severity::Warning
        } else {
            Severity::Ok
        }
    }

    /// Tous les etats, une ligne chacun : infobulle du resume.
    pub fn technical_detail(&self) -> String {
        self.main.technical_detail()
    }

    pub fn chips(&self) -> Vec<Rc<StatusChip>> {
        let main = &self.main;
        // Antenne absente du serveur : le serveur repond, c'est un etat de la station, jamais « SERVEUR PERDU ». Ni encodeur, ni piges, ni traitement ne
        // tournent alors : rien d'autre a ecrire.
        let not_hosted = !self.is_demo && main.is_air_not_hosted() && main.server_connected.get() && !main.is_session_expired.get();
        let mut chips = vec![self.server_chip(not_hosted), self.database_chip()];
        if !not_hosted {
            chips.extend(
                main.encoders
                    .with(|encoders| encoders.iter().map(|encoder| encoder_chip(encoder)).collect::<Vec<_>>()),
            );
            chips.push(self.logger_chip());
            if let Some(label) = main.console_label.get() {
                let severity = if main.console_connected.get() {
                    Severity::Ok
                } else {
                    Severity::Warning
                };
                chips.push(StatusChip::new(
                    "console",
                    label,
                    severity,
                    "Icon.sliders-horizontal",
                    main.console_tooltip.get(),
                ));
            }
            chips.extend(self.processing_chip());
        }
        if let Some(alert) = main.audio_alert.get() {
            chips.push(StatusChip::new(
                "audio",
                "SORTIE SON COUPÉE",
                Severity::Error,
                "Icon.volume-x",
                alert,
            ));
        }
        if main.is_update_ready() {
            chips.push(StatusChip::new(
                "update",
                "MISE À JOUR PRÊTE",
                Severity::Info,
                "Icon.refresh-cw",
                main.update_ready_tooltip(),
            ));
        }
        chips
    }

    fn server_chip(&self, not_hosted: bool) -> Rc<StatusChip> {
        let main = &self.main;
        if self.is_demo {
            let detail = "Mode démonstration : aucun serveur n'est relié, l'antenne est simulée sur ce poste.";
            return StatusChip::new("server", "SERVEUR : AUCUN", Severity::Info, "Icon.server", detail);
        }
        if not_hosted {
            let state = main.air_hosting_state.get();
            let severity = match station_hosting_text::severity_of(state.as_deref()) {
                Severity::Error => Severity::Error,
                _ => Severity::Warning,
            };
            let icon = station_hosting_text::icon_of(state.as_deref());
            return StatusChip::new("server", main.server_label(), severity, icon, main.air_hosting_detail());
        }
        let is_alert = main.is_server_chip_alert();
        let severity = if is_alert || main.server_encrypted.get() == Some(false) {
            Severity::Warning
        } else {
            Severity::Ok
        };
        let icon = if is_alert { "Icon.cloud-off" } else { "Icon.server" };
        let detail = if main.is_session_expired.get() {
            main.session_expired_detail()
        } else {
            "Liaison au serveur d'antenne"
        };
        StatusChip::new("server", main.server_label(), severity, icon, detail)
    }

    fn database_chip(&self) -> Rc<StatusChip> {
        let (severity, detail) = if self.main.database_connected.get() {
            (Severity::Ok, "Base de données du serveur : OK")
        } else {
            (
                Severity::Error,
                "Base de données perdue : l'antenne continue sur la playlist chargée",
            )
        };
        StatusChip::new("base", self.main.database_label(), severity, "Icon.database", detail)
    }

    fn logger_chip(&self) -> Rc<StatusChip> {
        match self.main.logger_alert.get() {
            Some(alert) => StatusChip::new(
                "logger",
                "PIGES COUPÉES",
                Severity::Warning,
                "Icon.archive",
                format!("Piges (logger d'antenne) : {alert}"),
            ),
            None => {
                let detail = if self.is_demo {
                    "Piges : pas d'enregistrement en démonstration"
                } else {
                    "Piges : l'heure en cours s'enregistre"
                };
                StatusChip::new("logger", "PIGES OK", Severity::Ok, "Icon.archive", detail)
            }
        }
    }

    fn processing_chip(&self) -> Option<Rc<StatusChip>> {
        let main = &self.main;
        let severity = match main.processing_state.get() {
            ProcessingState::Off => return None,
            ProcessingState::Processed => Severity::Ok,
            ProcessingState::Failsafe => Severity::Error,
            _ => Severity::Warning,
        };
        let label = if severity == Severity::Ok {
            "STEREO TOOL TRAITÉ".to_owned()
        } else {
            format!("STEREO TOOL {}", main.processing_label().replace("TRAITEMENT : ", ""))
        };
        let detail = main.processing_detail.get().filter(|detail| !detail.trim().is_empty());
        let detail = detail.unwrap_or_else(|| main.processing_label().to_owned());
        Some(StatusChip::new(
            "processing",
            label,
            severity,
            "Icon.audio-lines",
            format!("Traitement Stereo Tool : {detail}"),
        ))
    }
}

fn encoder_chip(encoder: &EncoderStatusViewModel) -> Rc<StatusChip> {
    let severity = if encoder.is_connected.get() {
        Severity::Ok
    } else if encoder.is_stalled.get() {
        Severity::Warning
    } else {
        Severity::Error
    };
    let count = encoder.listeners.get();
    let listeners = if encoder.is_connected.get() {
        format!(" · {count} auditeur{}", if count > 1 { "s" } else { "" })
    } else {
        String::new()
    };
    StatusChip::new(
        format!("enc:{}", encoder.name),
        format!("{} {}", encoder.name.to_uppercase(), encoder.state_label()),
        severity,
        "Icon.radio",
        format!("{} ({}) : {}{listeners}", encoder.name, encoder.format, encoder.state_label()),
    )
}
