//! Porte de `Security/TotpService.cs`.

use std::sync::Arc;
use std::time::Duration;

use chrono::TimeDelta;
use radio_contracts::{DateTime, TotpEnrollmentDto, contract_version, json, totp_guide};
use radio_server_core::security::ServerSecretBox;
use radio_server_data::{DbError, RadioDb, RadioDbContext, UserRecoveryCodeRow, UserRow, UserTotpRow, params, transaction};
use ring::hmac;
use serde_json::{Map, Value, json};

use super::audit_service::AuditService;
use super::login_throttle::LoginThrottle;
use super::token_service::TokenService;
use super::totp::{self, recovery_codes};
use crate::admin;
use crate::error::{ApiError, Result};
use crate::support::{Clock, fixed_time_equals, from_base64url, from_unix_seconds, random, to_base64url, unix_seconds};

/// Ce qui reste a faire apres un mot de passe accepte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TotpStep {
    /// Rien : exigence eteinte (RADIO_TOTP=off), la session s'ouvre.
    None,
    /// Le compte a une appli reliee : code a 6 chiffres, ou code de secours.
    Verify,
    /// Pas d'appli reliee : enrolement avant d'entrer.
    Enroll,
}

/// Etat de la double authentification d'un compte (pages Comptes, Mon compte, ligne de commande).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TotpAccountState {
    pub confirmed: bool,
    pub pending: bool,
    pub confirmed_at_utc: Option<DateTime>,
    pub recovery_codes_left: i32,
}

/// Jeton de deuxieme etape lu et verifie : compte, etape, empreinte du mot de passe a son emission, nonce.
#[derive(Clone)]
pub struct TotpChallenge {
    pub user_id: i32,
    pub step: TotpStep,
    pub stamp: String,
    pub nonce: String,
    pub expires_utc: DateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TotpOutcome {
    /// Code accepte. `recovery_codes` : les codes de secours tires, rendus cette seule fois (enrolement, nouveaux codes) ; vide sinon.
    Accepted { recovery_codes: Vec<String> },
    /// Code de secours accepte, il ne resservira plus ; il en reste tant.
    AcceptedRecovery { left: i32 },
    /// Code faux.
    Invalid,
    /// Code exact, mais de ce pas ou d'un pas anterieur deja accepte pour ce compte.
    Replayed,
    /// Secret illisible : la cle de chiffrement a ete perdue ou a change.
    Unreadable,
    /// Trop d'echecs : refuse sans rien verifier.
    Throttled { retry_after: TimeDelta },
    /// Le jeton ne correspond plus a l'enrolement en cours.
    Stale,
}

impl TotpOutcome {
    pub fn ok(&self) -> bool {
        matches!(self, TotpOutcome::Accepted { .. } | TotpOutcome::AcceptedRecovery { .. })
    }
}

/// Au-dela, ce n'est ni un code ni un code de secours : pas de travail sur une saisie demesuree.
const MAX_CODE_LENGTH: usize = 64;
/// Freine la force brute, apres un code comme apres un mot de passe faux.
pub(crate) const FAILURE_DELAY: Duration = Duration::from_millis(400);
/// Client note au journal pour ce qui vient des pages.
const ADMIN_CLIENT: &str = "administration web";

/// Double authentification (ADR-0056), partagee par l'API des postes et l'administration web : jetons de deuxieme etape, enrolement, verification des codes,
/// anti-rejeu, codes de secours, limitation ([`LoginThrottle`]) et audit. Ni secret, ni code, ni code de secours n'atteint un journal ou une ligne d'audit. Ne
/// concerne que les connexions par mot de passe : les jetons de session, leur reprise et leur renouvellement ne passent jamais par ici.
pub struct TotpService {
    db: RadioDb,
    secrets: Arc<ServerSecretBox>,
    challenge_key: hmac::Key,
    required: bool,
    throttle: Arc<LoginThrottle>,
    audit: AuditService,
    now: Clock,
}

impl TotpService {
    /// Duree de la saisie du code : le temps de sortir son telephone.
    pub const VERIFY_LIFETIME: TimeDelta = TimeDelta::minutes(5);
    /// Duree de l'enrolement : le temps d'installer une appli depuis le magasin de son telephone.
    pub const ENROLL_LIFETIME: TimeDelta = TimeDelta::minutes(20);

    /// `keys` : signature des jetons de deuxieme etape, par une cle derivee du secret de l'API, a part de celle des jetons de session. `secrets` : chiffrement
    /// au repos (ADR-0057), cle hors de la base ; `None` : aucune cle, personne ne peut relier de telephone. `required` : vrai sauf RADIO_TOTP=off.
    pub fn new(
        db: &RadioDb,
        keys: &TokenService,
        secrets: Option<Arc<ServerSecretBox>>,
        required: bool,
        throttle: Arc<LoginThrottle>,
        audit: AuditService,
        now: Clock,
    ) -> Self {
        let no_key = || {
            Arc::new(ServerSecretBox::unavailable(
                "Aucune clé de chiffrement : définissez RADIO_SECRETS_KEY.",
            ))
        };
        Self {
            db: db.clone(),
            secrets: secrets.unwrap_or_else(no_key),
            challenge_key: hmac::Key::new(hmac::HMAC_SHA256, &keys.derive_key("radio-totp-challenge-v1")),
            required,
            throttle,
            audit,
            now,
        }
    }

    pub fn required(&self) -> bool {
        self.required
    }

    /// Pourquoi aucune cle n'est disponible pour le secret des telephones (journal, jamais a l'ecran) ; `None` quand tout va bien.
    pub fn key_problem(&self) -> Option<&str> {
        self.secrets.problem()
    }

    /// Valeur de RADIO_TOTP : vide ou « on » : exigence active ; « off » : eteinte pour tout le serveur. Autre valeur : le demarrage s'arrete, une faute de
    /// frappe ne doit pas ouvrir le serveur en silence, ni bloquer quelqu'un qui croyait l'avoir fermee.
    pub fn parse_required(value: Option<&str>) -> Result<bool> {
        let shown = value.unwrap_or_default();
        match shown.trim().to_lowercase().as_str() {
            "" | "on" => Ok(true),
            "off" => Ok(false),
            _ => Err(ApiError::argument(format!("RADIO_TOTP : valeur inconnue « {shown} » (on ou off)"))),
        }
    }

    // ------------------------------------------------------------------ jeton de deuxieme etape

    /// Le poste qui annonce ce contrat sait-il franchir ces etapes ? En dessous de 1.20, ou illisible : non.
    pub fn client_understands(contract_header: Option<&str>) -> bool {
        let number = |part: Option<&str>| part.filter(|p| p.bytes().all(|b| b.is_ascii_digit()))?.parse::<i32>().ok();
        let mut parts = contract_header.unwrap_or_default().trim().split('.');
        let (Some(major), Some(minor)) = (number(parts.next()), number(parts.next())) else {
            return false;
        };
        major > contract_version::MAJOR || (major == contract_version::MAJOR && minor >= totp_guide::FIRST_CONTRACT_MINOR)
    }

    /// Etape suivante d'un mot de passe accepte.
    pub async fn next_step(&self, user: &UserRow) -> Result<TotpStep> {
        if !self.required {
            return Ok(TotpStep::None);
        }
        let confirmed = self
            .db
            .context()
            .query::<UserTotpRow>()
            .filter("`UserId` = ? AND `ConfirmedAtUtc` IS NOT NULL", params![user.id])
            .any()
            .await?;
        Ok(if confirmed { TotpStep::Verify } else { TotpStep::Enroll })
    }

    /// Jeton court de deuxieme etape : deux segments et une cle derivee a part, il ne peut donc jamais passer pour un jeton porteur, ni l'inverse. Ne donne
    /// acces a rien d'autre qu'a la suite de cette connexion.
    pub fn issue_challenge(&self, user: &UserRow, step: TotpStep) -> Result<String> {
        let (name, lifetime) = match step {
            TotpStep::None => return Err(ApiError::argument("Pas d'étape à franchir. (Parameter 'step')")),
            TotpStep::Verify => ("verify", Self::VERIFY_LIFETIME),
            TotpStep::Enroll => ("enroll", Self::ENROLL_LIFETIME),
        };
        let mut payload = Map::new();
        payload.insert("p".into(), json!(name));
        payload.insert("sub".into(), json!(user.id));
        payload.insert("st".into(), json!(admin::stamp(user)));
        payload.insert("n".into(), json!(to_base64url(random::<16>())));
        payload.insert("exp".into(), json!(unix_seconds((self.now)() + lifetime)));
        let body = to_base64url(json::DEFAULT.to_vec(&payload).expect("textes et nombres"));
        let mac = to_base64url(hmac::sign(&self.challenge_key, body.as_bytes()));
        Ok(format!("{body}.{mac}"))
    }

    /// Jeton valide pour cette etape, pas encore expire ; `None` sinon (exigence eteinte comprise : il n'y a plus d'etape a franchir).
    pub fn read_challenge(&self, token: &str, expected: TotpStep) -> Option<TotpChallenge> {
        if !self.required || token.len() > 1024 {
            return None;
        }
        let (body, mac) = token.split_once('.')?;
        hmac::verify(&self.challenge_key, body.as_bytes(), &from_base64url(mac)?).ok()?;
        let root: Map<String, Value> = serde_json::from_slice(&from_base64url(body)?).ok()?;
        let text = |name: &str| root.get(name).and_then(Value::as_str);
        let step = match text("p")? {
            "enroll" => TotpStep::Enroll,
            "verify" => TotpStep::Verify,
            _ => return None,
        };
        let expires_utc = from_unix_seconds(root.get("exp")?.as_i64()?)?;
        if step != expected || expires_utc <= (self.now)() {
            return None;
        }
        Some(TotpChallenge {
            user_id: root.get("sub")?.as_i64()?.try_into().ok()?,
            step,
            stamp: text("st")?.to_owned(),
            nonce: text("n")?.to_owned(),
            expires_utc,
        })
    }

    /// Compte d'un jeton : existe toujours, actif, mot de passe inchange depuis l'emission ; `None` sinon.
    pub async fn resolve(&self, challenge: &TotpChallenge) -> Result<Option<UserRow>> {
        let user: Option<UserRow> = self
            .db
            .context()
            .query()
            .filter("`Id` = ?", params![challenge.user_id])
            .first()
            .await?;
        Ok(user.filter(|u| u.is_enabled && fixed_time_equals(admin::stamp(u).as_bytes(), challenge.stamp.as_bytes())))
    }

    // ------------------------------------------------------------------ enrolement

    /// Cle et QR code de l'enrolement. Le meme jeton rend toujours le meme secret (recharger la page, rouvrir l'ecran) ; un autre jeton, donc une autre
    /// connexion par mot de passe, en tire un nouveau : quelqu'un qui connaitrait le mot de passe et aurait lance un enrolement avant le titulaire ne connait
    /// pas le secret que celui-ci va confirmer. `None` si le compte a deja une appli reliee : le secret ne ressort jamais d'un enrolement confirme. Sans cle de
    /// chiffrement : [`ApiError::TotpKeyUnavailable`], rien n'est ecrit, jamais en clair.
    pub async fn begin_enrollment(&self, user: &UserRow, challenge: &TotpChallenge) -> Result<Option<TotpEnrollmentDto>> {
        let secret = match self.pending_secret(user, challenge).await {
            // Deux premieres demandes simultanees (double clic, page rouverte) : la seconde relit ce que la premiere vient d'ecrire, une seule fois.
            Err(ApiError::Core(radio_server_core::CoreError::Db(DbError::Update(_) | DbError::Concurrency))) => {
                self.pending_secret(user, challenge).await?
            }
            result => result?,
        };
        let Some(secret) = secret else { return Ok(None) };
        let key = totp::to_base32(&secret);
        let uri = totp::otp_auth_uri(&user.username, &key);
        let qr_rows = totp::qr_rows(&uri).ok_or_else(|| ApiError::invalid("Nom de compte trop long pour un QR code."))?;
        Ok(Some(TotpEnrollmentDto {
            issuer: totp_guide::ISSUER.into(),
            account: user.username.clone(),
            secret: key,
            otp_auth_uri: uri,
            qr_rows,
            digits: totp::DIGITS as i32,
            period_seconds: totp::PERIOD_SECONDS as i32,
        }))
    }

    /// Secret en attente de ce jeton, tire au besoin ; `None` si l'enrolement est deja confirme.
    async fn pending_secret(&self, user: &UserRow, challenge: &TotpChallenge) -> Result<Option<Vec<u8>>> {
        let mut ctx = self.db.context();
        let row = ctx
            .query::<UserTotpRow>()
            .filter("`UserId` = ?", params![user.id])
            .tracked_first()
            .await?;
        if row.as_ref().is_some_and(|r| r.confirmed_at_utc.is_some()) {
            return Ok(None);
        }
        if let Some(problem) = self.secrets.problem() {
            tracing::error!("Double authentification de {} : enrolement impossible, {problem}", user.username);
            self.audit
                .refused(
                    &user.username,
                    "totp.enroll",
                    None,
                    Some("refusé : clé de chiffrement indisponible"),
                    None,
                )
                .await;
            return Err(ApiError::TotpKeyUnavailable(problem.to_owned()));
        }
        if let Some(row) = &row
            && row.enroll_nonce.as_deref() == Some(&challenge.nonce)
            && let Some(secret) = self.unprotect(&row.secret_protected, user.id)
        {
            return Ok(Some(secret));
        }
        let secret = totp::new_secret();
        let fresh = UserTotpRow {
            user_id: user.id,
            secret_protected: self.protect(&secret, user.id)?,
            confirmed_at_utc: None,
            last_step: 0,
            enroll_nonce: Some(challenge.nonce.clone()),
            created_at_utc: (self.now)(),
        };
        if row.is_none() {
            ctx.add(&mut fresh.clone()).await?;
            return Ok(Some(secret.to_vec()));
        }
        // Conditionnel : un enrolement confirme entre-temps n'est pas remplace.
        let updated = ctx
            .query::<UserTotpRow>()
            .filter("`UserId` = ? AND `ConfirmedAtUtc` IS NULL", params![user.id])
            .update(
                "`SecretProtected` = ?, `EnrollNonce` = ?, `LastStep` = 0, `CreatedAtUtc` = ?",
                params![fresh.secret_protected, fresh.enroll_nonce, fresh.created_at_utc],
            )
            .await?;
        Ok((updated == 1).then(|| secret.to_vec()))
    }

    /// Premier code de l'appli : l'enrolement devient effectif et ses dix codes de secours sont tires, rendus cette seule fois. Le pas de ce code est deja
    /// consomme : il ne rouvrira pas une seconde session. Echec : compte dans la limitation des tentatives.
    pub async fn confirm_enrollment(
        &self,
        user: &UserRow,
        challenge: &TotpChallenge,
        code: &str,
        client: Option<&str>,
        remote: Option<&str>,
    ) -> Result<TotpOutcome> {
        let attempt = Attempt { user, client, remote };
        let turn = self.throttle.turn(remote).await;
        let outcome = self.confirm(&attempt, challenge, code).await?;
        drop(turn);
        slow_down(outcome).await
    }

    async fn confirm(&self, attempt: &Attempt<'_>, challenge: &TotpChallenge, code: &str) -> Result<TotpOutcome> {
        let Attempt { user, client, remote } = *attempt;
        if let Some(refused) = self.throttled(attempt).await {
            return Ok(refused);
        }
        let mut ctx = self.db.context();
        let row: Option<UserTotpRow> = ctx.query().filter("`UserId` = ?", params![user.id]).first().await?;
        let secret = row
            .filter(|r| r.confirmed_at_utc.is_none() && r.enroll_nonce.as_deref() == Some(&challenge.nonce))
            .and_then(|r| self.unprotect(&r.secret_protected, user.id));
        let Some(secret) = secret else { return Ok(TotpOutcome::Stale) };
        let now = (self.now)();
        let Some(step) = totp::match_step(&secret, &digits_only(code), now) else {
            return Ok(self.failed(attempt, TotpOutcome::Invalid, "enrôlement : code refusé").await);
        };
        // Conditionnel : deux envois simultanes du meme formulaire ne tirent pas deux jeux de codes. Une seule transaction : jamais un compte relie sans codes
        // de secours.
        let recovery_codes = transaction!(ctx, {
            let updated = ctx
                .query::<UserTotpRow>()
                .filter(
                    "`UserId` = ? AND `ConfirmedAtUtc` IS NULL AND `EnrollNonce` = ?",
                    params![user.id, challenge.nonce.as_str()],
                )
                .update("`ConfirmedAtUtc` = ?, `LastStep` = ?, `EnrollNonce` = NULL", params![now, step])
                .await?;
            if updated == 1 {
                replace_recovery_codes(&mut ctx, user.id).await.map(Some)
            } else {
                Ok(None)
            }
        })?;
        let Some(recovery_codes) = recovery_codes else {
            return Ok(TotpOutcome::Stale);
        };
        self.throttle.success(remote, &user.username);
        let details = format!(
            "{} : appli reliée, {} codes de secours tirés",
            client.unwrap_or_default(),
            recovery_codes.len()
        );
        self.audit.log(&user.username, "totp.enroll", None, Some(&details), remote).await;
        Ok(TotpOutcome::Accepted { recovery_codes })
    }

    // ------------------------------------------------------------------ connexion

    /// Code a 6 chiffres ou code de secours, selon sa forme. Refus (compte dans la limitation), rejeu (refuse), secret illisible (refuse : jamais d'entree sans
    /// verification ; un code de secours passe encore, il ne depend pas de la cle de chiffrement).
    pub async fn verify(&self, user: &UserRow, code: &str, client: Option<&str>, remote: Option<&str>) -> Result<TotpOutcome> {
        let attempt = Attempt { user, client, remote };
        let turn = self.throttle.turn(remote).await;
        let outcome = self.check(&attempt, code, None).await?;
        drop(turn);
        slow_down(outcome).await
    }

    /// `digits_only_refusal` : seul un code a 6 chiffres convient, et voici ce que dit le journal sinon.
    async fn check(&self, attempt: &Attempt<'_>, code: &str, digits_only_refusal: Option<&str>) -> Result<TotpOutcome> {
        let Attempt { user, client, remote } = *attempt;
        if let Some(refused) = self.throttled(attempt).await {
            return Ok(refused);
        }
        let digits = digits_only(code);
        if digits.len() != totp::DIGITS {
            if let Some(what) = digits_only_refusal {
                return Ok(self.failed(attempt, TotpOutcome::Invalid, what).await);
            }
            let given = Some(code)
                .filter(|c| radio_contracts::text::len(c) <= MAX_CODE_LENGTH)
                .unwrap_or_default();
            return self.try_recovery(attempt, &recovery_codes::normalize(given)).await;
        }
        let mut ctx = self.db.context();
        let row: Option<UserTotpRow> = ctx
            .query()
            .filter("`UserId` = ? AND `ConfirmedAtUtc` IS NOT NULL", params![user.id])
            .first()
            .await?;
        let Some(row) = row else { return Ok(TotpOutcome::Stale) };
        let Some(secret) = self.unprotect(&row.secret_protected, user.id) else {
            tracing::warn!(
                "Double authentification de {} : secret illisible (cle de chiffrement perdue ou changee ?) ; reinitialisez ce compte : page du compte, ou radio-server user totp-reset",
                user.username
            );
            let details = format!(
                "{} : secret illisible, clé de chiffrement perdue ou changée ?",
                client.unwrap_or_default()
            );
            self.audit.refused(&user.username, "login.totp", None, Some(&details), remote).await;
            return Ok(TotpOutcome::Unreadable);
        };
        let Some(step) = totp::match_step(&secret, &digits, (self.now)()) else {
            return Ok(self.failed(attempt, TotpOutcome::Invalid, "code refusé").await);
        };
        // Atomique : de deux requetes simultanees avec le meme code, une seule passe, y compris sur deux processus.
        let updated = ctx
            .query::<UserTotpRow>()
            .filter("`UserId` = ? AND `LastStep` < ?", params![user.id, step])
            .update("`LastStep` = ?", params![step])
            .await?;
        if updated != 1 {
            return Ok(self.failed(attempt, TotpOutcome::Replayed, "code déjà utilisé").await);
        }
        self.throttle.success(remote, &user.username);
        Ok(TotpOutcome::Accepted {
            recovery_codes: Vec::new(),
        })
    }

    async fn try_recovery(&self, attempt: &Attempt<'_>, normalized: &str) -> Result<TotpOutcome> {
        let Attempt { user, client, remote } = *attempt;
        if !recovery_codes::looks_like_recovery_code(normalized) {
            return Ok(self.failed(attempt, TotpOutcome::Invalid, "code refusé").await);
        }
        let hash = recovery_codes::hash(user.id, normalized);
        let mut ctx = self.db.context();
        let rows: Vec<(i32, String)> = ctx
            .query::<UserRecoveryCodeRow>()
            .filter("`UserId` = ? AND `UsedAtUtc` IS NULL", params![user.id])
            .columns("`Id`, `CodeHash`")
            .await?;
        let mut matched = None;
        for (id, stored) in &rows {
            if fixed_time_equals(hash.as_bytes(), stored.as_bytes()) {
                matched = Some(*id);
            }
        }
        let Some(id) = matched else {
            return Ok(self.failed(attempt, TotpOutcome::Invalid, "code de secours refusé").await);
        };
        // Atomique : un code de secours ne sert qu'une fois, meme envoye deux fois en meme temps.
        let updated = ctx
            .query::<UserRecoveryCodeRow>()
            .filter("`Id` = ? AND `UsedAtUtc` IS NULL", params![id])
            .update("`UsedAtUtc` = ?", params![(self.now)()])
            .await?;
        if updated != 1 {
            return Ok(self.failed(attempt, TotpOutcome::Invalid, "code de secours déjà utilisé").await);
        }
        let left = rows.len() as i32 - 1;
        self.throttle.success(remote, &user.username);
        let details = format!("{} : code de secours utilisé, {left} restant(s)", client.unwrap_or_default());
        self.audit.log(&user.username, "login.recovery", None, Some(&details), remote).await;
        Ok(TotpOutcome::AcceptedRecovery { left })
    }

    /// Nouveaux codes de secours, sur presentation d'un code a 6 chiffres frais (« Mon compte ») : les anciens ne valent plus rien. Meme limitation et meme
    /// anti-rejeu qu'une connexion.
    pub async fn regenerate_recovery_codes(&self, user: &UserRow, code: &str, remote: Option<&str>) -> Result<TotpOutcome> {
        let attempt = Attempt {
            user,
            client: Some(ADMIN_CLIENT),
            remote,
        };
        let turn = self.throttle.turn(remote).await;
        let refusal = "nouveaux codes de secours : code refusé";
        let checked = self.check(&attempt, code, Some(refusal)).await?;
        drop(turn);
        if !checked.ok() {
            return slow_down(checked).await;
        }
        let mut ctx = self.db.context();
        let recovery_codes = transaction!(ctx, { replace_recovery_codes(&mut ctx, user.id).await })?;
        let details = format!(
            "{ADMIN_CLIENT} : {} nouveaux codes de secours, les anciens ne valent plus",
            recovery_codes.len()
        );
        self.audit
            .log(&user.username, "totp.recovery-codes", None, Some(&details), remote)
            .await;
        Ok(TotpOutcome::Accepted { recovery_codes })
    }

    // ------------------------------------------------------------------ limitation et audit

    async fn throttled(&self, attempt: &Attempt<'_>) -> Option<TotpOutcome> {
        let retry_after = self.throttle.retry_after(attempt.remote, &attempt.user.username)?;
        self.refuse(attempt, "refusé, trop de tentatives").await;
        Some(TotpOutcome::Throttled { retry_after })
    }

    async fn failed(&self, attempt: &Attempt<'_>, outcome: TotpOutcome, what: &str) -> TotpOutcome {
        let locked = self.throttle.failure(attempt.remote, &attempt.user.username);
        self.refuse(attempt, what).await;
        if locked {
            self.refuse(attempt, "trop d'échecs de code, essais bloqués depuis cette adresse")
                .await;
        }
        outcome
    }

    async fn refuse(&self, attempt: &Attempt<'_>, what: &str) {
        let details = format!("{} : {what}", attempt.client.unwrap_or_default());
        self.audit
            .refused(&attempt.user.username, "login.totp", None, Some(&details), attempt.remote)
            .await;
    }

    // ------------------------------------------------------------------ secret au repos

    /// Chiffre avec [`ServerSecretBox`] (ADR-0057), cle hors de la base : une copie de la base seule ne donne pas les secrets.
    fn protect(&self, secret: &[u8], user_id: i32) -> Result<String> {
        Ok(self.secrets.protect(&totp::to_base32(secret), &secret_purpose(user_id))?)
    }

    /// `None` si le secret ne se dechiffre pas : aucune cle, cle perdue ou changee, ligne alteree ou d'un autre compte.
    fn unprotect(&self, stored: &str, user_id: i32) -> Option<Vec<u8>> {
        totp::from_base32(&self.secrets.unprotect(Some(stored), &secret_purpose(user_id))?)
    }
}

/// Un essai de code : qui, depuis quel poste et quelle adresse.
#[derive(Clone, Copy)]
struct Attempt<'a> {
    user: &'a UserRow,
    client: Option<&'a str>,
    remote: Option<&'a str>,
}

/// L'attente apres un code faux, une fois le tour de l'adresse rendu.
async fn slow_down(outcome: TotpOutcome) -> Result<TotpOutcome> {
    if matches!(outcome, TotpOutcome::Invalid | TotpOutcome::Replayed) {
        tokio::time::sleep(FAILURE_DELAY).await;
    }
    Ok(outcome)
}

/// Le compte entre dans le but du chiffrement : une ligne copiee sur un autre compte ne se dechiffre pas.
fn secret_purpose(user_id: i32) -> String {
    format!("totp|{user_id}")
}

/// Une seule transaction (celle de l'appelant) : jamais un compte avec moitie d'anciens et moitie de nouveaux codes.
async fn replace_recovery_codes(ctx: &mut RadioDbContext, user_id: i32) -> std::result::Result<Vec<String>, DbError> {
    ctx.query::<UserRecoveryCodeRow>()
        .filter("`UserId` = ?", params![user_id])
        .delete()
        .await?;
    let codes = recovery_codes::new();
    let mut rows: Vec<UserRecoveryCodeRow> = codes
        .iter()
        .map(|code| UserRecoveryCodeRow {
            user_id,
            code_hash: recovery_codes::hash(user_id, &recovery_codes::normalize(code)),
            ..Default::default()
        })
        .collect();
    ctx.add_range(&mut rows).await?;
    Ok(codes)
}

/// Saisie reduite a ses chiffres si elle n'est faite que de chiffres et d'espaces (« 123 456 ») ; sinon vide, jamais un code par accident.
fn digits_only(code: &str) -> String {
    if radio_contracts::text::len(code) > MAX_CODE_LENGTH {
        return String::new();
    }
    let compact: String = code.chars().filter(|c| !matches!(c, ' ' | '\u{A0}')).collect();
    let compact = compact.trim();
    if compact.bytes().all(|b| b.is_ascii_digit()) {
        compact.to_owned()
    } else {
        String::new()
    }
}
