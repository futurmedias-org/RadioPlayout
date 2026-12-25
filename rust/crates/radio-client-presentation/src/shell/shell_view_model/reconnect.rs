//! Session expiree ou code du telephone redemande, antenne ouverte : l'ecran de connexion s'ouvre dans un volet de la coquille, sans voile. Ni la session, ni
//! l'audio ne changent : le jeton neuf arrive sur le client de l'antenne, qui repart de lui-meme.

use std::rc::Rc;

use radio_audio::TimeSpan;
use radio_contracts::totp_guide;

use super::ShellViewModel;
use crate::{
    services::UiClock,
    shell::{Severity, ToastShow},
    view_models::ConnectViewModel,
};

/// Le code se prevoit : un bandeau le dit ce temps avant l'echeance, en millisecondes.
const CODE_WARNING_MS: i64 = 5 * 60 * 1000;

impl ShellViewModel {
    pub fn is_reconnecting(&self) -> bool {
        self.reconnection.with(Option::is_some)
    }

    /// Le serveur a refuse le jeton et ce poste sait rouvrir la session.
    pub fn show_session_expired_banner(&self) -> bool {
        self.session.main.is_session_expired.get() && self.session.server.reconnect.is_some()
    }

    /// Bandeau du code attendu, jamais par-dessus une session expiree : « Se reconnecter » passe d'abord.
    pub fn show_code_due_banner(&self) -> bool {
        self.is_code_due.get() && !self.session.main.is_session_expired.get() && self.session.server.enter_code.is_some()
    }

    pub fn code_due_text(&self) -> &'static str {
        "Code de votre téléphone à saisir : en attendant, ce poste regarde sans rien changer."
    }

    pub fn code_due_detail(&self) -> String {
        // Relu quand le bandeau s'affiche.
        self.is_code_due.get();
        let air = if self.session.holds_air() {
            "L'antenne que ce poste tient continue de jouer. "
        } else {
            "L'antenne continue sur le serveur. "
        };
        let intro = self.code_intro().replace(" L'antenne continue pendant que vous le saisissez.", "");
        format!("{air}{intro}")
    }

    fn code_intro(&self) -> String {
        totp_guide::reverify_intro(self.session.server.code_minutes.as_ref().and_then(|minutes| minutes()))
    }

    /// Branche « Se reconnecter » (sa commande est dans l'antenne) et le code redemande sur le volet de cette coquille.
    pub(super) fn bind_reconnection(&self, clock: &dyn UiClock) {
        if self.session.server.reconnect.is_some() {
            let shell = self.this.clone();
            self.session.main.set_reconnect_handler(Some(Rc::new(move || {
                if let Some(shell) = shell.upgrade() {
                    shell.open_reconnection();
                }
            })));
        }
        if self.session.server.is_code_due.is_none() {
            return;
        }
        let shell = self.this.clone();
        self.session.keep(clock.tick().subscribe(move |tick| {
            let Some(shell) = shell.upgrade() else { return };
            shell.since_code_check.set(shell.since_code_check.get() + tick.delta);
            if shell.since_code_check.get() >= TimeSpan::from_secs(1) {
                shell.since_code_check.set(TimeSpan::ZERO);
                shell.check_code();
            }
        }));
    }

    fn open_reconnection(&self) {
        if let Some(create) = self.session.server.reconnect.as_ref().filter(|_| !self.is_reconnecting()) {
            self.show_reconnection(create());
        }
    }

    /// « Saisir le code », ou l'echeance elle-meme : le volet du code, sauf si un autre est deja ouvert.
    pub(super) fn enter_code(&self) {
        let is_possible = !self.is_reconnecting() && !self.session.main.is_session_expired.get();
        if let Some(create) = self.session.server.enter_code.as_ref().filter(|_| is_possible) {
            self.show_reconnection(create());
        }
    }

    fn show_reconnection(&self, screen: Rc<ConnectViewModel>) {
        // Serveur passe a un contrat que ce poste ne parle plus : la version nouvelle attend la sortie du poste.
        screen.updates.set(self.updates.clone());
        let done = Rc::downgrade(&screen);
        let later = done.clone();
        screen.reconnected.on(&self.this, move |shell, ()| {
            let Some(screen) = done.upgrade() else { return };
            shell.close_reconnection(&screen);
            // Ce que l'ecran vient d'ecrire (codes de secours restants) survit a sa fermeture.
            shell.toasts.show(&screen.status.get(), Severity::Info, None);
            shell.check_code();
        });
        screen.reconnect_cancelled.on(&self.this, move |shell, ()| {
            if let Some(screen) = later.upgrade() {
                shell.close_reconnection(&screen);
            }
        });
        self.reconnection.set(Some(screen));
    }

    fn close_reconnection(&self, screen: &Rc<ConnectViewModel>) {
        if self.reconnection.get().as_ref() == Some(screen) {
            self.reconnection.set(None);
        }
    }

    /// Relit l'echeance : bandeau, volet ouvert une fois a l'echeance, rappel un peu avant.
    pub fn check_code(&self) {
        let Some(is_due) = self.session.server.is_code_due.clone() else {
            return;
        };
        let now = (self.utc_now)();
        let due = is_due(now);
        if self.is_code_due.set(due) && due {
            self.enter_code();
        }
        let at = self.session.server.code_due_utc.as_ref().and_then(|at| at());
        if let Some(at) = at.filter(|at| !due && *at > now && *at <= now.add_ms(CODE_WARNING_MS) && self.warned_for.get() != Some(*at)) {
            self.warned_for.set(Some(at));
            self.toasts.show(
                "Code de votre téléphone dans quelques minutes",
                Severity::Info,
                Some(&self.code_intro()),
            );
        }
    }
}
