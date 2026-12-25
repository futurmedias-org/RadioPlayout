//! Second facteur : le code du telephone, le premier enrolement, les codes de secours, et le code redemande sur une session.

use std::sync::Arc;

use radio_client_core::{ApiError, Error, api::api_client::ApiClient};
use radio_contracts::{LoginResponse, api_error_codes, totp_guide};

use super::{ConnectErrorPlace, ConnectFailure, ConnectStep, ConnectViewModel, Outcome, opening::reason_of};
use crate::abstractions::background;

impl ConnectViewModel {
    /// Mot de passe accepte, un code est attendu : le mot de passe est oublie ici, le jeton court attend le code. Un compte sans appli reliee voit aussitot les
    /// instructions et le QR code.
    pub(super) async fn begin_second_factor(&self, api: Arc<ApiClient>, required: &ApiError) -> Outcome {
        self.password.set("");
        if !self.supports_second_factor.get() {
            return Err(ConnectFailure::Said(
                "Ce compte demande un code à 6 chiffres, que ce client ne sait pas saisir. Utilisez le poste à jour, ou demandez à la personne qui gère les \
                 comptes de réinitialiser le vôtre."
                    .to_owned(),
                ConnectErrorPlace::Credentials,
            ));
        }
        let challenge = required.error.as_ref().and_then(|e| e.challenge.clone()).unwrap_or_default();
        self.second_factor_api.replace(Some(api.clone()));
        self.challenge.replace(Some(challenge.clone()));
        self.recovery_codes_left.set(None);
        self.totp_code.set("");
        self.set_status("");
        if required.code() == Some(api_error_codes::TOTP_REQUIRED) {
            self.step.set(ConnectStep::Code);
            return Ok(());
        }
        match background(async move { api.begin_totp_enrollment(&challenge).await }).await {
            Ok(enrollment) => {
                self.enrollment.set(Some(enrollment));
                self.step.set(ConnectStep::Enroll);
                Ok(())
            }
            Err(error) => {
                self.forget_second_factor();
                // Le serveur n'a pas de cle de chiffrement : il ne peut pas relier de telephone.
                if error.api().and_then(ApiError::code) == Some(api_error_codes::TOTP_KEY_UNAVAILABLE) {
                    return Err(ConnectFailure::Said(
                        totp_guide::KEY_UNAVAILABLE.to_owned(),
                        ConnectErrorPlace::Credentials,
                    ));
                }
                Err(error.into())
            }
        }
    }

    pub(super) fn can_submit_code(&self) -> bool {
        !self.is_busy.get() && self.show_code_entry() && self.totp_code.with(|code| !code.trim().is_empty())
    }

    /// Valide le code : a la connexion, la session s'ouvre ; a l'enrolement, il devient effectif et les codes de secours s'affichent.
    pub(super) async fn submit_code(&self) {
        if self.step.get() == ConnectStep::SessionCode {
            return self.run(self.submit_session_code()).await;
        }
        let waiting = self.second_factor_api.borrow().clone().zip(self.challenge.borrow().clone());
        if let Some((api, challenge)) = waiting {
            self.run(self.submit_login_code(api, challenge)).await;
        }
    }

    async fn submit_login_code(&self, api: Arc<ApiClient>, challenge: String) -> Outcome {
        let (code, name, remember) = (
            self.totp_code.get().trim().to_owned(),
            self.client_name(),
            self.stay_signed_in.get(),
        );
        self.set_status("");
        let client = api.clone();
        let enrolling = self.step.get() == ConnectStep::Enroll;
        let refused = if enrolling {
            let confirmed =
                background(async move { client.confirm_totp_enrollment(&challenge, &code, name.as_deref(), remember).await }).await;
            match confirmed {
                Ok(confirmed) => {
                    self.totp_code.set("");
                    self.enrollment.set(None);
                    self.pending_login.replace(Some(confirmed.login));
                    self.recovery_codes_text.set(confirmed.recovery_codes.join("\n"));
                    self.step.set(ConnectStep::RecoveryCodes);
                    return Ok(());
                }
                Err(error) => error,
            }
        } else {
            match background(async move { client.verify_totp(&challenge, &code, name.as_deref(), remember).await }).await {
                Ok(login) => {
                    self.recovery_codes_left.set(login.recovery_codes_left);
                    self.finish_second_factor(api, login).await;
                    return Ok(());
                }
                Err(error) => error,
            }
        };
        if refused.api().and_then(ApiError::code) == Some(api_error_codes::TOTP_CHALLENGE_EXPIRED) {
            self.cancel_second_factor();
            self.set_error(totp_guide::CHALLENGE_EXPIRED, ConnectErrorPlace::Credentials);
            return Ok(());
        }
        self.refuse_code(refused, enrolling)
    }

    /// Un code refuse s'ecrit sous son champ, vide pour le suivant ; toute autre erreur suit son chemin.
    fn refuse_code(&self, error: Error, enrolling: bool) -> Outcome {
        let Some(api) = error.api() else { return Err(error.into()) };
        let text = match api.code() {
            Some(api_error_codes::TOTP_INVALID) if enrolling => totp_guide::ENROLL_INVALID.to_owned(),
            Some(api_error_codes::TOTP_INVALID) => totp_guide::CODE_INVALID.to_owned(),
            Some(api_error_codes::TOTP_REPLAYED) => totp_guide::CODE_REPLAYED.to_owned(),
            Some(api_error_codes::TOTP_UNREADABLE) => totp_guide::UNREADABLE.to_owned(),
            _ if api.status == 429 => format!("Trop d'essais : {}", reason_of(api)),
            _ => return Err(error.into()),
        };
        self.totp_code.set("");
        self.set_error(text, ConnectErrorPlace::SecondFactor);
        Ok(())
    }

    /// Code redemande : sur l'antenne ouverte, il rend ses gestes a la session ; a la reprise « Rester connecté », il la rouvre. Un compte sans telephone relie
    /// repasse par le mot de passe, qui menera a relier le nouveau ; une session terminee entre-temps aussi.
    async fn submit_session_code(&self) -> Outcome {
        let (code, name) = (self.totp_code.get().trim().to_owned(), self.client_name());
        self.set_status("");
        let open = self.reconnect.clone().filter(|_| self.session_code_only.get());
        let refused = if let Some(live) = open {
            let client = live.clone();
            match background(async move { client.confirm_session_code(&code).await }).await {
                Ok(renewed) => {
                    self.totp_code.set("");
                    self.complete_session_code(&live, &renewed);
                    return Ok(());
                }
                Err(error) => error,
            }
        } else {
            let waiting = self.second_factor_api.borrow().clone().zip(self.resume_token.borrow().clone());
            let Some((api, renewal)) = waiting else { return Ok(()) };
            let client = api.clone();
            match background(async move { client.resume_session(&renewal, name.as_deref(), Some(&code)).await }).await {
                Ok(resumed) => {
                    self.recovery_codes_left.set(resumed.recovery_codes_left);
                    self.resume_token.replace(None);
                    self.forget_second_factor();
                    self.complete_login(&api, resumed, true).await;
                    return Ok(());
                }
                Err(error) => error,
            }
        };
        let no_phone = refused.api().and_then(ApiError::code) == Some(api_error_codes::TOTP_ENROLLMENT_REQUIRED);
        if let Some(ended) = refused.api().filter(|api| no_phone || api.is_session_ended()) {
            // Le code ne peut plus venir (telephone reinitialise), ou la session n'existe plus : le mot de passe, sur le meme ecran.
            if self.session_code_only.get() {
                self.session_code_only.set(false);
                self.forget_second_factor();
            } else {
                self.forget_kept().await;
                self.cancel_second_factor();
            }
            let text = if no_phone {
                totp_guide::REVERIFY_NO_PHONE.to_owned()
            } else {
                format!("Session terminée ({}) : entrez votre mot de passe.", reason_of(ended))
            };
            self.set_error(text, ConnectErrorPlace::Credentials);
            return Ok(());
        }
        self.refuse_code(refused, false)
    }

    /// Code redemande accepte sur l'antenne ouverte : les gestes reviennent, rien d'autre ne change.
    fn complete_session_code(&self, live: &ApiClient, renewed: &LoginResponse) {
        self.config.remember_session_token(live.token().as_deref());
        let next = renewed.second_factor_minutes.filter(|m| *m > 0);
        let next = next
            .map(|m| format!(" Il sera redemandé {}.", totp_guide::every(m)))
            .unwrap_or_default();
        let left = renewed
            .recovery_codes_left
            .map(|left| totp_guide::recovery_left(left) + " ")
            .unwrap_or_default();
        self.set_status(format!("{left}Code accepté : tous vos gestes reviennent.{next}"));
        self.reconnected.raise(&());
    }

    /// Les codes de secours sont notes : on entre.
    pub(super) async fn finish_recovery_codes(&self) {
        let opened = self.second_factor_api.borrow().clone().zip(self.pending_login.borrow().clone());
        if let Some((api, login)) = opened {
            self.finish_second_factor(api, login).await;
        }
    }

    async fn finish_second_factor(&self, api: Arc<ApiClient>, login: LoginResponse) {
        self.forget_second_factor();
        match &self.reconnect {
            Some(live) => self.complete_reconnect(live, login).await,
            None => self.complete_login(&api, login, false).await,
        }
    }

    /// Retour au mot de passe : le jeton court est oublie, la connexion en cours abandonnee. A la reprise « Rester connecté », la session gardee le reste tant
    /// qu'une autre connexion ne la remplace pas.
    pub(super) fn cancel_second_factor(&self) {
        self.resume_token.replace(None);
        self.forget_second_factor();
        self.set_status("");
    }

    /// « Plus tard » : le jeton court et le code sont oublies, le client de l'antenne reste tel quel.
    pub(super) fn cancel_reconnect(&self) {
        self.cancel_second_factor();
        self.reconnect_cancelled.raise(&());
    }

    /// Plus rien en memoire de cette etape : jeton court, code, cle, codes de secours.
    fn forget_second_factor(&self) {
        self.second_factor_api.replace(None);
        self.challenge.replace(None);
        self.pending_login.replace(None);
        self.totp_code.set("");
        self.enrollment.set(None);
        self.recovery_codes_text.set("");
        self.step.set(ConnectStep::Credentials);
    }
}
