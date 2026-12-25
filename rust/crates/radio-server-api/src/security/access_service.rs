//! Porte de `Security/AccessService.cs` : le point de verification unique des droits (ADR-0059). API, WebSocket, administration web et OIDC passent par ici.

use std::collections::HashMap;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::http::header::WWW_AUTHENTICATE;
use chrono::TimeDelta;
use radio_contracts::{AccountAccess, ApiErrorDto, DateTime, api_error_codes, perm, permission_catalog, text, totp_guide};
use radio_server_data::{RadioDb, UserRow, iam_accounts, params};

use super::principal::Principal;
use super::session_service::{SESSION_CLAIM, SessionService, SessionState};
use crate::error::{Result, db_error_name};
use crate::http::{Ctx, Response, error, json_reply, set_static};
use crate::support::{Clock, Lock, system_clock};

/// Les droits d'un compte sont relus en base au plus une fois par [`DEFAULT_TTL`](Self::DEFAULT_TTL) : un poste qui bat une fois par seconde ne fait pas une requete
/// par battement, et un droit retire s'applique aux sessions ouvertes en moins d'une minute. Dans ce processus, un changement fait par
/// [`UserService`](super::UserService) s'applique tout de suite. Base injoignable : la derniere lecture continue de valoir, l'antenne ne depend pas d'elle.
pub struct AccessService {
    db: RadioDb,
    ttl: TimeDelta,
    now: Clock,
    cache: Lock<Cache>,
    /// Postes qui tiennent l'antenne : ils gardent les lectures dont leur son depend (`perm::KEPT_WHILE_ON_AIR`).
    pub holders: AirHolders,
    /// Sessions des postes (contrat 1.23) : une session terminee n'a plus aucun droit, une session dont le code du telephone est du ne garde que ses lectures.
    /// `None` : aucune session suivie.
    sessions: Option<Arc<SessionService>>,
    /// Derniere ligne « session.code_due » ecrite, par session.
    code_due_journaled: Lock<HashMap<String, DateTime>>,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<i32, (AccountAccess, DateTime)>,
    /// Change a chaque oubli : une lecture commencee avant lui ne se range pas.
    version: u64,
}

impl AccessService {
    pub const DEFAULT_TTL: TimeDelta = TimeDelta::seconds(30);
    /// Une ligne « session.code_due » au plus par session et par periode.
    pub const CODE_DUE_JOURNAL_PERIOD: TimeDelta = TimeDelta::minutes(5);

    pub fn new(db: &RadioDb, ttl: Option<TimeDelta>, now: Option<Clock>, sessions: Option<Arc<SessionService>>) -> Self {
        Self {
            db: db.clone(),
            ttl: ttl.unwrap_or(Self::DEFAULT_TTL),
            now: now.unwrap_or_else(system_clock),
            cache: Lock::default(),
            holders: AirHolders::default(),
            sessions,
            code_due_journaled: Lock::default(),
        }
    }

    /// Oublie les droits lus d'un compte : la prochaine demande les relit.
    pub fn invalidate(&self, user_id: i32) {
        let mut cache = self.cache.lock();
        cache.entries.remove(&user_id);
        cache.version += 1;
    }

    /// Droits d'un compte, au plus vieux de `ttl`. Compte supprime ou desactive : aucun droit, sans couper sa session.
    pub async fn for_user(&self, user_id: i32) -> Result<AccountAccess> {
        let now = (self.now)();
        if let Some((access, read_at)) = self.cache.lock().entries.get(&user_id)
            && now - *read_at < self.ttl
        {
            return Ok(access.clone());
        }
        self.read_and_keep(user_id).await
    }

    /// Droits relus en base, maintenant, et gardes pour les suivantes : les pages de l'administration web, qu'un humain ouvre une a une ; ce qu'il vient
    /// d'accorder ou de retirer se voit tout de suite, y compris d'un autre processus.
    pub async fn fresh(&self, user: &Principal) -> Result<AccountAccess> {
        self.read_and_keep(user.user_id()).await
    }

    /// Droits de cette identite (jeton de poste ou session web), bornes par l'etat de sa session de poste.
    pub async fn for_principal(&self, user: &Principal) -> Result<AccountAccess> {
        let id = user.user_id();
        if id <= 0 {
            return Ok(AccountAccess::NONE);
        }
        let access = self.for_user(id).await?;
        let Some(sessions) = &self.sessions else { return Ok(access) };
        Ok(match sessions.state(user).await {
            SessionState::Ended => AccountAccess::NONE,
            SessionState::CodeDue => access.within(perm::KEPT_WHILE_CODE_DUE),
            _ => access,
        })
    }

    async fn read_and_keep(&self, user_id: i32) -> Result<AccountAccess> {
        let version = self.cache.lock().version;
        match self.read(user_id).await {
            Ok(access) => {
                let mut cache = self.cache.lock();
                if cache.version == version {
                    cache.entries.insert(user_id, (access.clone(), (self.now)()));
                }
                Ok(access)
            }
            Err(failure) => {
                // Base injoignable : les droits connus valent toujours, on retentera a la prochaine demande.
                let Some((access, _)) = self.cache.lock().entries.get(&user_id).cloned() else {
                    return Err(failure.into());
                };
                tracing::warn!(
                    "Droits du compte {user_id} non relus ({}) : la derniere lecture reste valable",
                    db_error_name(&failure)
                );
                Ok(access)
            }
        }
    }

    async fn read(&self, user_id: i32) -> std::result::Result<AccountAccess, radio_server_data::DbError> {
        let mut ctx = self.db.context();
        let Some(mut user) = ctx.query::<UserRow>().filter("`Id` = ?", params![user_id]).first().await? else {
            return Ok(AccountAccess::NONE);
        };
        // Compte cree ou change par une version plus ancienne (mise a jour glissante, retour arriere) : repris de ses colonnes sans attendre le prochain
        // demarrage.
        if !iam_accounts::is_current(&user) {
            iam_accounts::migrate_one(&self.db, user_id).await?;
            match ctx.query::<UserRow>().filter("`Id` = ?", params![user_id]).first().await? {
                Some(row) => user = row,
                None => return Ok(AccountAccess::NONE),
            }
        }
        Ok(iam_accounts::access(Some(&user), &iam_accounts::rules(&mut ctx, user_id).await?))
    }

    /// La decision : le compte detient ce droit, ou tient l'antenne de cette station et le droit fait partie des lectures qui gardent son son.
    pub fn allows(&self, access: &AccountAccess, user_name: &str, permission: &str, station: Option<&str>) -> bool {
        access.can(permission, station)
            || station.is_some_and(|s| perm::KEPT_WHILE_ON_AIR.contains(&permission) && self.holders.is_holder(s, user_name))
    }

    /// La meme decision, pour cette identite.
    pub async fn is_allowed(&self, user: &Principal, permission: &str, station: Option<&str>) -> Result<bool> {
        Ok(self.allows(&self.for_principal(user).await?, user.user_name(), permission, station))
    }

    /// Faut-il noter ce refus « code du telephone attendu » ? Une fois par session (ou par compte sans session) et par periode : un poste bloque qui insiste ne
    /// remplit pas le journal.
    fn code_due_to_journal(&self, user: &Principal) -> bool {
        let key = match user.claim(SESSION_CLAIM).filter(|sid| !sid.is_empty()) {
            Some(sid) => format!("sid:{sid}"),
            None => format!("user:{}", user.user_name().to_lowercase()),
        };
        let now = (self.now)();
        let mut seen = self.code_due_journaled.lock();
        if seen.get(&key).is_some_and(|last| now - *last < Self::CODE_DUE_JOURNAL_PERIOD) {
            return false;
        }
        if seen.len() >= 1000 {
            seen.retain(|_, last| now - *last < Self::CODE_DUE_JOURNAL_PERIOD);
        }
        seen.insert(key, now);
        true
    }
}

/// Qui tient l'antenne de chaque station ici : note a la prise et a chaque battement dont le bail se renouvelle, retire a la restitution. Une entree vaut tant que
/// les battements arrivent.
pub struct AirHolders {
    holders: Lock<HashMap<String, (String, DateTime)>>,
    now: Clock,
}

impl Default for AirHolders {
    fn default() -> Self {
        Self::new(system_clock())
    }
}

impl AirHolders {
    pub const LIFETIME: TimeDelta = TimeDelta::seconds(30);

    pub fn new(now: Clock) -> Self {
        Self {
            holders: Lock::default(),
            now,
        }
    }

    pub fn note(&self, station: &str, user: &str) {
        self.holders.lock().insert(text::upper(station), (user.to_owned(), (self.now)()));
    }

    pub fn forget(&self, station: &str) {
        self.holders.lock().remove(&text::upper(station));
    }

    pub fn is_holder(&self, station: &str, user: &str) -> bool {
        self.holders
            .lock()
            .get(&text::upper(station))
            .is_some_and(|held| self.is_live(held, user))
    }

    /// Ce compte tient-il l'antenne d'une station, quelle qu'elle soit ?
    pub fn holds_any(&self, user: &str) -> bool {
        self.holders.lock().values().any(|held| self.is_live(held, user))
    }

    fn is_live(&self, (holder, seen): &(String, DateTime), user: &str) -> bool {
        text::eq_ignore_case(holder, user) && (self.now)() - *seen < Self::LIFETIME
    }
}

/// La decision d'acces d'une route, donnee a sa declaration : [`authorize`] la lit avant le gestionnaire, un test les enumere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteDecision {
    /// Ouverte a tous, sans compte (sante, connexion, flux public).
    Public(&'static str),
    /// Tout compte connecte : la route ne parle que de lui.
    SignedIn(&'static str),
    /// Un de ces droits sur la station de la route (`{code}`) ; sans droit nomme : n'importe quel droit sur cette station.
    OnStation(&'static [&'static str]),
    /// Un de ces droits sur au moins une station : la station se lit dans le corps ou la base, le gestionnaire verifie ensuite sur elle.
    OnAnyStation(&'static [&'static str]),
    /// Un de ces droits de tout le serveur.
    OnServer(&'static [&'static str]),
    /// Compte connecte, puis la decision depend de la requete : le gestionnaire la prend, par [`AccessService`].
    InHandler(&'static str, &'static [&'static str]),
    /// La route a son propre justificatif, lu par le gestionnaire : WebSocket, mandataire Stereo Tool, authentification externe d'un ingress.
    OwnCredential(&'static str, &'static [&'static str]),
    /// Page de l'administration web : session par cookie, droits relus a chaque page (voir [`page_access`](crate::admin::page_access)).
    Page(crate::admin::PageDecision),
}

impl RouteDecision {
    /// Ce qu'applique la barriere, pour un compte, sur une station. Une page a la sienne.
    pub fn allows(&self, access: &AccountAccess, holders: &AirHolders, user_name: &str, station: Option<&str>) -> bool {
        match self {
            Self::Public(_) | Self::OwnCredential(..) | Self::SignedIn(_) | Self::InHandler(..) => true,
            Self::OnStation([]) => station.is_some_and(|s| access.can_see_station(s) || holders.is_holder(s, user_name)),
            Self::OnStation(permissions) => station.is_some_and(|s| {
                permissions
                    .iter()
                    .any(|p| access.can(p, Some(s)) || (perm::KEPT_WHILE_ON_AIR.contains(p) && holders.is_holder(s, user_name)))
            }),
            Self::OnAnyStation(permissions) => permissions.iter().any(|p| access.can_anywhere(p)) || holders.holds_any(user_name),
            Self::OnServer(permissions) => permissions.iter().any(|p| access.can(p, None)),
            Self::Page(page) => page.allows(access),
        }
    }

    /// Droits nommes par la decision.
    pub fn permissions(&self) -> &'static [&'static str] {
        match self {
            Self::Public(_) | Self::SignedIn(_) => &[],
            Self::OnStation(p) | Self::OnAnyStation(p) | Self::OnServer(p) | Self::InHandler(_, p) | Self::OwnCredential(_, p) => p,
            Self::Page(page) => page.permissions(),
        }
    }
}

/// Barriere de l'API (`AccessGate`) : applique la decision d'une route avant son gestionnaire. `Err` : le refus a rendre.
pub(crate) async fn authorize(ctx: &Ctx, decision: &RouteDecision) -> std::result::Result<(), crate::http::Failure> {
    let (permissions, station) = match decision {
        RouteDecision::Public(_) | RouteDecision::OwnCredential(..) | RouteDecision::Page(_) => return Ok(()),
        RouteDecision::SignedIn(_) | RouteDecision::InHandler(..) => return ctx.user().map(|_| ()),
        RouteDecision::OnStation(p) => (p, ctx.route.get("code")),
        RouteDecision::OnAnyStation(p) | RouteDecision::OnServer(p) => (p, None),
    };
    let user = ctx.user()?;
    let access = ctx.access.for_principal(user).await?;
    if decision.allows(&access, &ctx.access.holders, user.user_name(), station) {
        return Ok(());
    }
    Err(refusal(ctx, permissions.first().unwrap_or(&perm::ANTENNE_VOIR), station)
        .await
        .into())
}

/// 401 d'une demande sans jeton valide.
pub fn challenge() -> Response {
    let mut response = error(
        StatusCode::UNAUTHORIZED,
        "non authentifié",
        Some("jeton absent, invalide ou expiré"),
    );
    set_static(&mut response, WWW_AUTHENTICATE, "Bearer realm=\"radio\"");
    response
}

/// Refus 403 lisible par un poste et par un humain : le droit manquant, en clair et par son code.
pub fn permission_refusal(permission: &str, station: Option<&str>) -> Response {
    let on = station.map(|s| format!(" sur {s}")).unwrap_or_default();
    json_reply(
        StatusCode::FORBIDDEN,
        &ApiErrorDto {
            error: "accès refusé".into(),
            detail: Some(format!(
                "votre compte n'a pas le droit « {} »{on}",
                permission_catalog::label_of(permission)
            )),
            code: Some(api_error_codes::PERMISSION_DENIED.into()),
            permission: Some(permission.into()),
            ..Default::default()
        },
    )
}

/// Refus d'une demande : la session dit s'il manque seulement le code du telephone (contrat 1.23 : le compte detient le droit, il revient avec le code), ou
/// vraiment un droit.
pub async fn refusal(ctx: &Ctx, permission: &str, station: Option<&str>) -> Response {
    let Some(user) = &ctx.principal else {
        return permission_refusal(permission, station);
    };
    let code_due = ctx.sessions.state(user).await == SessionState::CodeDue
        && ctx.access.for_user(user.user_id()).await.is_ok_and(|full| match station {
            None => full.can_anywhere(permission),
            Some(_) => full.can(permission, station),
        });
    if !code_due {
        return permission_refusal(permission, station);
    }
    // Sans cette trace, un poste qui ne redemande pas le code (« plus aucune action ») ne laisserait rien a lire ici.
    if ctx.access.code_due_to_journal(user) {
        let on = station.map(|s| format!(" sur {s}")).unwrap_or_default();
        let details = format!(
            "geste refusé, code du téléphone attendu : « {} »{on} ({} {})",
            permission_catalog::label_of(permission),
            ctx.method(),
            ctx.path
        );
        ctx.audit
            .refused(user.user_name(), "session.code_due", None, Some(&details), ctx.remote())
            .await;
    }
    json_reply(
        StatusCode::FORBIDDEN,
        &ApiErrorDto {
            error: "code requis".into(),
            detail: Some(totp_guide::REVERIFY_REFUSED.into()),
            code: Some(api_error_codes::TOTP_SESSION_REQUIRED.into()),
            permission: Some(permission.into()),
            ..Default::default()
        },
    )
}
