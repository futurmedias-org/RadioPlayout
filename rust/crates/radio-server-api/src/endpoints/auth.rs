//! Connexion, deuxieme etape, sessions et compte du poste (`/api/auth/*`).

use axum::http::StatusCode;
use axum::http::header::RETRY_AFTER;
use chrono::TimeDelta;
use radio_contracts::{
    ApiErrorDto, LoginRequest, LoginResponse, LogoutRequest, SessionResumeRequest, StationSummaryDto, TotpEnrollConfirmRequest,
    TotpEnrollConfirmResponse, TotpEnrollRequest, TotpSessionRequest, TotpVerifyRequest, UserDto, api_error_codes as codes,
    contract_version, totp_guide,
};
use radio_server_data::{ApiSessionRow, UserRow};
use serde::Serialize;

use super::stations_for;
use crate::error::Result;
use crate::http::body::AUTH_LIMIT;
use crate::http::{Ctx, Failure, Reply, Response, Routes, Services, empty, error, json_reply, ok};
use crate::security::{
    FAILURE_DELAY, LoginThrottle, ResumeOutcome, RouteDecision, SESSION_CLAIM, TotpChallenge, TotpOutcome, TotpService, TotpStep,
};

const SECOND_STEP: RouteDecision = RouteDecision::Public("deuxième étape de la connexion : le jeton court fait foi");

// Chacune va au bout meme si le client raccroche : un essai interrompu compte, une session ouverte est notee.
pub(super) fn map(routes: &mut Routes) {
    routes
        .post("/api/auth/login", RouteDecision::Public("connexion par mot de passe"), login)
        .run_to_end();
    routes.post("/api/auth/totp/verify", SECOND_STEP, totp_verify).run_to_end();
    routes.post("/api/auth/totp/enroll", SECOND_STEP, totp_enroll).run_to_end();
    routes
        .post("/api/auth/totp/enroll/confirm", SECOND_STEP, totp_enroll_confirm)
        .run_to_end();
    let decision =
        RouteDecision::Public("reprise « Rester connecté » : le jeton de renouvellement fait foi, et le code du téléphone quand il est dû");
    routes.post("/api/auth/resume", decision, resume).run_to_end();
    let decision = RouteDecision::SignedIn("donne le code du téléphone redemandé à sa propre session");
    routes.post("/api/auth/totp/session", decision, totp_session).run_to_end();
    let decision =
        RouteDecision::Public("met fin à sa propre session : celle du jeton porteur, ou celle du jeton de renouvellement présenté");
    routes.post("/api/auth/logout", decision, logout).run_to_end();
    let decision = RouteDecision::SignedIn("renouvelle sa propre session, droits relus en base");
    routes.post("/api/auth/refresh", decision, refresh).run_to_end();
    routes.get("/api/auth/me", RouteDecision::SignedIn("son propre compte et ses droits"), me);
}

fn coded(status: StatusCode, title: &str, detail: &str, code: &str) -> Response {
    json_reply(
        status,
        &ApiErrorDto {
            error: title.into(),
            detail: Some(detail.into()),
            code: Some(code.into()),
            ..Default::default()
        },
    )
}

fn session_ended(why: &str) -> Response {
    let detail = format!("{why} : reconnectez-vous avec votre mot de passe");
    coded(StatusCode::UNAUTHORIZED, "session terminée", &detail, codes::SESSION_ENDED)
}

fn challenge_expired() -> Response {
    coded(
        StatusCode::UNAUTHORIZED,
        "étape expirée",
        totp_guide::CHALLENGE_EXPIRED,
        codes::TOTP_CHALLENGE_EXPIRED,
    )
}

fn too_many_attempts(ctx: &Ctx, wait: TimeDelta) -> Response {
    ctx.set_header(RETRY_AFTER, &LoginThrottle::seconds(wait).to_string());
    let detail = format!(
        "trop d'échecs de connexion depuis cette adresse : réessayez dans {}",
        LoginThrottle::describe(wait)
    );
    error(StatusCode::TOO_MANY_REQUESTS, "trop de tentatives", Some(&detail))
}

/// Reponse d'un code refuse ; `invalid` : le texte d'un code simplement faux, selon l'etape.
fn totp_refused(ctx: &Ctx, outcome: &TotpOutcome, invalid: &str) -> Response {
    match outcome {
        TotpOutcome::Throttled { retry_after } => too_many_attempts(ctx, *retry_after),
        TotpOutcome::Replayed => coded(
            StatusCode::UNAUTHORIZED,
            "code déjà utilisé",
            totp_guide::CODE_REPLAYED,
            codes::TOTP_REPLAYED,
        ),
        TotpOutcome::Unreadable => coded(
            StatusCode::CONFLICT,
            "second facteur illisible",
            totp_guide::UNREADABLE,
            codes::TOTP_UNREADABLE,
        ),
        TotpOutcome::Stale => challenge_expired(),
        _ => coded(StatusCode::UNAUTHORIZED, "code refusé", invalid, codes::TOTP_INVALID),
    }
}

fn recovery_left(outcome: &TotpOutcome) -> Option<i32> {
    match outcome {
        TotpOutcome::AcceptedRecovery { left } => Some(*left),
        _ => None,
    }
}

/// Reponse d'une session ouverte, reprise ou prolongee.
async fn login_response(services: &Services, user: &UserRow, session: &ApiSessionRow) -> Result<LoginResponse> {
    let (token, expires_utc) = services.tokens.issue(user, Some(&session.id));
    Ok(LoginResponse {
        token,
        expires_utc,
        user: services.users.dto(user).await?,
        stations: stations_for(services, user).await?,
        server_contract: contract_version::full(),
        server_version: services.context.server_version.clone(),
        recovery_codes_left: None,
        renewal_token: None,
        second_factor_due_utc: services.sessions.due_utc(session),
        second_factor_minutes: services.sessions.reverify_minutes(),
    })
}

/// Une connexion aboutie ouvre une session (contrat 1.23) : nommee dans le jeton, avec son jeton de renouvellement si le poste demande a rester connecte.
async fn open_session(ctx: &Ctx, user: &mut UserRow, client: Option<&str>, remember: bool, after_code: bool) -> Result<LoginResponse> {
    ctx.users.touch_login(user).await?;
    let (session, renewal) = ctx.sessions.open(user, client, after_code, remember).await?;
    let mut response = login_response(ctx, user, &session).await?;
    let kept = renewal
        .as_ref()
        .map(|_| format!("{} : rester connecté", client.unwrap_or_default()));
    ctx.audit
        .log(&user.username, "login", None, kept.as_deref().or(client), ctx.remote())
        .await;
    response.renewal_token = renewal;
    Ok(response)
}

async fn login(mut ctx: Ctx) -> Reply {
    let req: LoginRequest = ctx.json(AUTH_LIMIT).await?;
    let remote = ctx.remote();
    let client = req.client_name.as_deref();
    let named = |text: &str| format!("{} : {text}", client.unwrap_or_default());
    let who = if req.username.is_empty() { "?" } else { &req.username };

    // Limitation des tentatives (ADR-0044), partagee avec la connexion de l'administration web : au-dela du seuil, refus sans verifier.
    let turn = ctx.throttle.turn(remote).await;
    if let Some(wait) = ctx.throttle.retry_after(remote, &req.username) {
        drop(turn);
        let details = named("refusé, trop de tentatives");
        ctx.audit.refused(who, "login", None, Some(&details), remote).await;
        return Ok(too_many_attempts(&ctx, wait));
    }
    let checked = ctx.users.check_password(&req.username, &req.password).await?;
    let Some(mut user) = checked else {
        ctx.throttle.failure(remote, &req.username);
        drop(turn);
        ctx.audit.refused(who, "login", None, client, remote).await;
        tokio::time::sleep(FAILURE_DELAY).await;
        return Ok(error(StatusCode::UNAUTHORIZED, "identifiants refusés", None));
    };
    drop(turn);

    // Second facteur (ADR-0056). Les echecs ne sont pas oublies ici : sinon quiconque connait le mot de passe essaierait des codes sans limite. Ni jeton ni
    // session : seulement un jeton court pour la suite de cette connexion.
    let step = ctx.totp.next_step(&user).await?;
    let (title, detail, code) = match step {
        TotpStep::None => {
            ctx.throttle.success(remote, &req.username);
            let remember = req.remember == Some(true);
            return Ok(ok(&open_session(&ctx, &mut user, client, remember, false).await?));
        }
        TotpStep::Verify => (
            "code requis",
            "saisissez le code à 6 chiffres de votre appli, ou un code de secours",
            codes::TOTP_REQUIRED,
        ),
        TotpStep::Enroll => (
            "enrôlement requis",
            "reliez une appli de votre téléphone à ce compte avant d'entrer",
            codes::TOTP_ENROLLMENT_REQUIRED,
        ),
    };
    let announced = ctx.announced_contract().unwrap_or_default();
    if !TotpService::client_understands(Some(announced)) {
        let details = named(&format!("poste trop ancien pour la double authentification (contrat {announced})"));
        ctx.audit.refused(&user.username, "login", None, Some(&details), remote).await;
        return Ok(json_reply(
            StatusCode::UPGRADE_REQUIRED,
            &ApiErrorDto {
                error: "version de client incompatible".into(),
                detail: Some(format!(
                    "ce compte demande un code à 6 chiffres, ce client (contrat {announced}) ne sait pas le saisir : mettez à jour le client"
                )),
                server_contract: Some(contract_version::full()),
                ..Default::default()
            },
        ));
    }
    Ok(json_reply(
        StatusCode::FORBIDDEN,
        &ApiErrorDto {
            error: title.into(),
            detail: Some(detail.into()),
            server_contract: Some(contract_version::full()),
            code: Some(code.into()),
            challenge: Some(ctx.totp.issue_challenge(&user, step)?),
            ..Default::default()
        },
    ))
}

/// Le compte d'un jeton de deuxieme etape (contrat 1.20) : jamais un jeton porteur ; ces routes n'ouvrent rien sans lui.
async fn challenged(ctx: &Ctx, token: &str, step: TotpStep) -> std::result::Result<(TotpChallenge, UserRow), Failure> {
    let challenge = ctx.totp.read_challenge(token, step).ok_or_else(challenge_expired)?;
    let user = ctx.totp.resolve(&challenge).await?.ok_or_else(challenge_expired)?;
    Ok((challenge, user))
}

async fn totp_verify(mut ctx: Ctx) -> Reply {
    let req: TotpVerifyRequest = ctx.json(AUTH_LIMIT).await?;
    let (_, mut user) = challenged(&ctx, &req.challenge, TotpStep::Verify).await?;
    let client = req.client_name.as_deref();
    let outcome = ctx.totp.verify(&user, &req.code, client, ctx.remote()).await?;
    if !outcome.ok() {
        return Ok(totp_refused(&ctx, &outcome, totp_guide::CODE_INVALID));
    }
    let mut response = open_session(&ctx, &mut user, client, req.remember == Some(true), true).await?;
    response.recovery_codes_left = recovery_left(&outcome);
    Ok(ok(&response))
}

async fn totp_enroll(mut ctx: Ctx) -> Reply {
    let req: TotpEnrollRequest = ctx.json(AUTH_LIMIT).await?;
    let (challenge, user) = challenged(&ctx, &req.challenge, TotpStep::Enroll).await?;
    Ok(match ctx.totp.begin_enrollment(&user, &challenge).await? {
        Some(enrollment) => ok(&enrollment),
        None => challenge_expired(),
    })
}

async fn totp_enroll_confirm(mut ctx: Ctx) -> Reply {
    let req: TotpEnrollConfirmRequest = ctx.json(AUTH_LIMIT).await?;
    let (challenge, mut user) = challenged(&ctx, &req.challenge, TotpStep::Enroll).await?;
    let client = req.client_name.as_deref();
    match ctx
        .totp
        .confirm_enrollment(&user, &challenge, &req.code, client, ctx.remote())
        .await?
    {
        TotpOutcome::Accepted { recovery_codes } => Ok(ok(&TotpEnrollConfirmResponse {
            login: open_session(&ctx, &mut user, client, req.remember == Some(true), true).await?,
            recovery_codes,
        })),
        refused => Ok(totp_refused(&ctx, &refused, totp_guide::ENROLL_INVALID)),
    }
}

/// Reprise « Rester connecté » au demarrage (contrat 1.23) : le jeton de renouvellement, jamais le mot de passe, et le code du telephone quand il est du. Aucune
/// limitation sur un jeton inconnu : 256 bits ne se devinent pas, et un poste qui presente un jeton expire n'est pas une attaque.
async fn resume(mut ctx: Ctx) -> Reply {
    let req: SessionResumeRequest = ctx.json(AUTH_LIMIT).await?;
    let client = req.client_name.as_deref();
    let named = |text: &str| format!("{} : {text}", client.unwrap_or_default());
    let check = ctx.sessions.check_renewal(&req.renewal_token).await?;
    let mut why = check.why;
    let mut resumable = check.outcome != ResumeOutcome::Ended;
    let code_due = check.outcome == ResumeOutcome::CodeRequired;
    if let (true, Some(user)) = (code_due, &check.user)
        && ctx.totp.next_step(user).await? != TotpStep::Verify
    {
        resumable = false;
        why = "plus de téléphone relié au compte : mot de passe requis";
    }
    let refused = async |name: &str, why: &str| {
        let details = named(&format!("refusé, {why}"));
        ctx.audit.refused(name, "resume", None, Some(&details), ctx.remote()).await;
        Ok(session_ended(why))
    };
    let (mut user, session) = match (check.user, check.session) {
        (Some(user), Some(session)) if resumable => (user, session),
        (user, _) => return refused(user.as_ref().map_or("?", |u| &u.username), why).await,
    };
    let mut recovery = None;
    if code_due {
        let Some(code) = req.code.as_deref().filter(|c| !c.trim().is_empty()) else {
            return Ok(json_reply(
                StatusCode::FORBIDDEN,
                &ApiErrorDto {
                    error: "code requis".into(),
                    detail: Some(totp_guide::REVERIFY_REFUSED.into()),
                    server_contract: Some(contract_version::full()),
                    code: Some(codes::TOTP_SESSION_REQUIRED.into()),
                    ..Default::default()
                },
            ));
        };
        let outcome = ctx.totp.verify(&user, code, client, ctx.remote()).await?;
        if !outcome.ok() {
            return Ok(totp_refused(&ctx, &outcome, totp_guide::CODE_INVALID));
        }
        recovery = recovery_left(&outcome);
    }
    // Terminee entre-temps par une deconnexion : elle ne revit pas.
    let Some(resumed) = ctx.sessions.resumed(&session.id, client, code_due).await? else {
        return refused(&user.username, "session terminée").await;
    };
    ctx.users.touch_login(&mut user).await?;
    let mut response = login_response(&ctx, &user, &resumed).await?;
    response.recovery_codes_left = recovery;
    let with_code = if code_due { ", code du téléphone accepté" } else { "" };
    let details = named(&format!("session reprise sans mot de passe{with_code}"));
    ctx.audit.log(&user.username, "resume", None, Some(&details), ctx.remote()).await;
    Ok(ok(&response))
}

/// Code du telephone redemande sur une session ouverte : 6 chiffres ou code de secours, jamais le mot de passe. La session retrouve ses droits tout de suite dans
/// ce processus.
async fn totp_session(mut ctx: Ctx) -> Reply {
    let req: TotpSessionRequest = ctx.json(AUTH_LIMIT).await?;
    let principal = ctx.user()?;
    let user = match ctx.users.get(principal.user_id()).await? {
        None => return Ok(session_ended("compte supprimé")),
        Some(user) if !user.is_enabled => return Ok(session_ended("compte désactivé")),
        Some(user) => user,
    };
    let mut recovery = None;
    if ctx.totp.required() {
        if ctx.totp.next_step(&user).await? != TotpStep::Verify {
            return Ok(coded(
                StatusCode::CONFLICT,
                "plus de téléphone relié",
                totp_guide::REVERIFY_NO_PHONE,
                codes::TOTP_ENROLLMENT_REQUIRED,
            ));
        }
        let outcome = ctx.totp.verify(&user, &req.code, Some("code redemandé"), ctx.remote()).await?;
        if !outcome.ok() {
            return Ok(totp_refused(&ctx, &outcome, totp_guide::CODE_INVALID));
        }
        recovery = recovery_left(&outcome);
    }
    let Some(session) = ctx.sessions.renew(principal, &user).await? else {
        return Ok(session_ended("session terminée"));
    };
    let renewed = ctx.sessions.code_accepted(&session.id, None).await?.unwrap_or(session);
    let mut response = login_response(&ctx, &user, &renewed).await?;
    response.recovery_codes_left = recovery;
    let details = format!(
        "code du téléphone accepté, session prolongée jusqu'au prochain code ({})",
        renewed.client_name.as_deref().unwrap_or("poste")
    );
    ctx.audit
        .log(&user.username, "session.totp", None, Some(&details), ctx.remote())
        .await;
    Ok(ok(&response))
}

/// Se deconnecter : la session du jeton porteur, et celle du jeton de renouvellement presente (jeton porteur deja expire). Toujours 204 : rien a apprendre a qui
/// essaierait.
async fn logout(mut ctx: Ctx) -> Reply {
    let req = ctx.optional_json::<LogoutRequest>(AUTH_LIMIT).await?.unwrap_or_default();
    let mut who = None;
    let mut ended: Option<String> = None;
    if let Some(principal) = &ctx.principal {
        who = Some(principal.user_name().to_owned());
        if let Some(sid) = principal.claim(SESSION_CLAIM).filter(|s| !s.is_empty())
            && ctx.sessions.end(sid).await?
        {
            ended = Some(sid.to_owned());
        }
    }
    if let Some(renewal) = req.renewal_token.as_deref().filter(|t| !t.is_empty()) {
        let check = ctx.sessions.check_renewal(renewal).await?;
        if let Some(held) = check.session.filter(|s| s.ended_at_utc.is_none() && Some(&s.id) != ended.as_ref())
            && ctx.sessions.end(&held.id).await?
        {
            ended = Some(held.id);
            who = who.or(check.user.map(|u| u.username));
        }
    }
    if ended.is_some() {
        let who = who.as_deref().unwrap_or("?");
        ctx.audit
            .log(who, "logout", None, Some("session terminée par le poste"), ctx.remote())
            .await;
    }
    Ok(empty(StatusCode::NO_CONTENT))
}

/// Renouvellement glissant (contrat 1.3) : un jeton encore valide contre un jeton neuf de meme duree, compte relu en base. Contrat 1.23 : une session terminee est
/// refusee ; une session dont le code du telephone est du se renouvelle quand meme, avec ses droits reduits aux lectures : l'antenne qu'elle tient ne depend jamais
/// du telephone.
async fn refresh(ctx: Ctx) -> Reply {
    let principal = ctx.user()?;
    let row = ctx.users.get(principal.user_id()).await?;
    let user = match row {
        Some(user) if user.is_enabled => user,
        row => {
            let why = if row.is_none() { "compte supprimé" } else { "compte désactivé" };
            ctx.audit
                .refused(principal.user_name(), "refresh", None, Some(why), ctx.remote())
                .await;
            return Ok(error(
                StatusCode::UNAUTHORIZED,
                "compte désactivé",
                Some("ce compte n'est plus actif : reconnectez-vous avec un compte autorisé"),
            ));
        }
    };
    let Some(session) = ctx.sessions.renew(principal, &user).await? else {
        ctx.audit
            .refused(&user.username, "refresh", None, Some("session terminée"), ctx.remote())
            .await;
        return Ok(session_ended("session terminée"));
    };
    let response = login_response(&ctx, &user, &session).await?;
    let details = format!(
        "jeton renouvelé jusqu'au {} UTC",
        response.expires_utc.naive().format("%Y-%m-%d %H:%M:%S")
    );
    ctx.audit.log(&user.username, "refresh", None, Some(&details), ctx.remote()).await;
    Ok(ok(&response))
}

#[derive(Serialize)]
struct Me {
    user: UserDto,
    stations: Vec<StationSummaryDto>,
}

async fn me(ctx: Ctx) -> Reply {
    Ok(match ctx.users.get(ctx.user()?.user_id()).await? {
        None => error(StatusCode::NOT_FOUND, "compte inconnu", None),
        Some(user) => ok(&Me {
            user: ctx.users.dto(&user).await?,
            stations: stations_for(&ctx, &user).await?,
        }),
    })
}
