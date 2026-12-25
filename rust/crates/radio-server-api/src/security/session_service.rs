//! Porte de `Security/SessionService.cs`.

use std::collections::HashMap;

use chrono::TimeDelta;
use radio_contracts::{DateTime, DateTimeKind, text};
use radio_server_data::{ApiSessionRow, RadioDb, RadioDbContext, UserRow, params};
use sha2::{Digest, Sha256};

use super::principal::{AuthScheme, Principal};
use crate::admin;
use crate::error::{ApiError, Result, db_error_name};
use crate::support::{Clock, Lock, fixed_time_equals, from_base64url, from_unix_seconds, hex_upper, random, to_base64url};

/// Champ du jeton porteur qui nomme la session.
pub const SESSION_CLAIM: &str = "sid";
/// Emission du jeton porteur (secondes Unix) : l'echeance du code d'un jeton sans session (serveur precedent) se compte depuis elle.
pub const ISSUED_CLAIM: &str = "iat";
const RENEWAL_PREFIX: &str = "rs1";

/// Etat de la session d'un jeton porteur, vu par une requete (contrat 1.23).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// Pas un jeton de poste (session de l'administration web, ticket) : rien a appliquer.
    None,
    /// Session vivante, code du telephone a jour (ou pas exige).
    Active,
    /// Le code du telephone est redemande : la session ne garde que ses lectures et l'antenne qu'elle tient.
    CodeDue,
    /// Session terminee (« Se déconnecter ») : plus aucun droit.
    Ended,
}

/// Reprise d'une session « Rester connecté » (POST /api/auth/resume).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeOutcome {
    /// La session reprend.
    Resumed,
    /// Le code du telephone est du : la session ne reprend qu'avec lui.
    CodeRequired,
    /// Jeton inconnu, illisible ou expire, session terminee, compte desactive, mot de passe change : il faut le mot de passe.
    Ended,
}

/// Ce que donne un jeton de renouvellement presente : la session et son compte quand il reste valable, la raison sinon (audit, jamais le jeton).
#[derive(Debug, Clone)]
pub struct ResumeCheck {
    pub outcome: ResumeOutcome,
    pub session: Option<ApiSessionRow>,
    pub user: Option<UserRow>,
    pub why: &'static str,
}

/// Sessions des postes (contrat 1.23, complement ADR-0056 du 2026-11-07). Chaque connexion ouvre une session nommee dans ses jetons porteurs (« sid ») ; elle
/// porte l'instant du dernier code du telephone, le jeton de renouvellement d'une session « Rester connecté » (son empreinte seulement) et sa fin. Le jeton
/// porteur reste sans etat : l'etat d'une session se relit en base au plus une fois par [`CACHE_TTL`](Self::CACHE_TTL) et par session, et tout de suite dans ce
/// processus apres un code ou une deconnexion. Base injoignable : le dernier etat connu vaut, sinon la session est vivante ; l'antenne ne depend jamais de la
/// base.
///
/// Code redemande (RADIO_TOTP_REVERIFY) : passe l'echeance, la session n'est ni coupee ni expiree ; ses droits se reduisent aux lectures
/// (`perm::KEPT_WHILE_CODE_DUE`) et l'antenne qu'elle tient continue par son bail. Le code la rend entiere (POST /api/auth/totp/session).
pub struct SessionService {
    db: RadioDb,
    code_required: bool,
    reverify: Option<TimeDelta>,
    remember: Option<TimeDelta>,
    now: Clock,
    cache: Lock<HashMap<String, Entry>>,
}

/// Etat d'une session lu en base : `exists` faux pour un « sid » inconnu (base restauree, ligne nettoyee).
#[derive(Clone, Copy)]
struct Entry {
    exists: bool,
    ended: bool,
    code_since: Option<DateTime>,
    read_at: DateTime,
}

impl Entry {
    fn of(row: &ApiSessionRow, now: DateTime) -> Self {
        Entry {
            exists: true,
            ended: row.ended_at_utc.is_some(),
            code_since: Some(row.second_factor_at_utc.unwrap_or(row.created_at_utc)),
            read_at: now,
        }
    }
}

impl SessionService {
    /// Code redemande toutes les 2 heures par defaut (« radio-server run », RADIO_TOTP_REVERIFY).
    pub const DEFAULT_REVERIFY: TimeDelta = TimeDelta::hours(2);
    pub const MIN_REVERIFY: TimeDelta = TimeDelta::minutes(5);
    pub const MAX_REVERIFY: TimeDelta = TimeDelta::days(7);
    /// Un poste « Rester connecté » arrete plus de 30 jours redemande le mot de passe (RADIO_SESSION_REMEMBER) ; chaque reprise repousse l'echeance.
    pub const DEFAULT_REMEMBER: TimeDelta = TimeDelta::days(30);
    pub const MIN_REMEMBER: TimeDelta = TimeDelta::hours(1);
    pub const MAX_REMEMBER: TimeDelta = TimeDelta::days(366);
    /// Un etat de session lu en base vaut ce temps dans un autre processus que celui qui l'a change.
    pub const CACHE_TTL: TimeDelta = TimeDelta::seconds(30);
    /// Une session terminee, ou sans renouvellement et inutilisee, quitte la base passe ce delai : ses jetons porteurs sont expires depuis longtemps.
    pub const RETENTION: TimeDelta = TimeDelta::days(14);

    /// `code_required` : la double authentification est exigee (RADIO_TOTP) ; sans elle, aucun code n'est redemande. `reverify` : intervalle du code redemande,
    /// `None` : jamais. `remember` : duree d'une session « Rester connecté » sans reprise, `None` : refusee sur ce serveur.
    pub fn new(db: &RadioDb, code_required: bool, reverify: Option<TimeDelta>, remember: Option<TimeDelta>, now: Clock) -> Self {
        Self {
            db: db.clone(),
            code_required,
            reverify,
            remember,
            now,
            cache: Lock::new(HashMap::new()),
        }
    }

    /// Intervalle du code redemande sur ce serveur ; `None` si la double authentification n'est pas exigee, ou sans intervalle.
    fn reverify_applied(&self) -> Option<TimeDelta> {
        self.reverify.filter(|_| self.code_required)
    }

    /// Intervalle en minutes, pour l'ecran du poste ; `None` quand rien n'est redemande.
    pub fn reverify_minutes(&self) -> Option<i32> {
        self.reverify_applied()
            .map(|span| (span.num_milliseconds() as f64 / 60_000.0).round_ties_even() as i32)
    }

    /// Duree d'un reglage : « 2h », « 90m », « 30d » (ou « 30j ») ; vide : `default` ; « off » ou « 0 » : `None` (eteint). Hors des bornes ou illisible : le
    /// demarrage s'arrete, une faute de frappe ne doit ni ouvrir ni fermer un serveur en silence.
    pub fn parse_duration(
        value: Option<&str>,
        default: TimeDelta,
        min: TimeDelta,
        max: TimeDelta,
        name: &str,
    ) -> Result<Option<TimeDelta>> {
        let shown = value.unwrap_or_default();
        let v = shown.trim().to_lowercase();
        if v.is_empty() {
            return Ok(Some(default));
        }
        if v == "off" || v == "0" {
            return Ok(None);
        }
        let mut chars = v.chars();
        let unit = chars.next_back();
        let digits = chars.as_str().trim();
        let count = Some(digits)
            .filter(|d| d.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|d| d.parse::<i32>().ok())
            .filter(|n| *n > 0)
            .map(i64::from);
        let span = match (unit, count) {
            (Some('m'), Some(n)) => TimeDelta::minutes(n),
            (Some('h'), Some(n)) => TimeDelta::hours(n),
            (Some('d' | 'j'), Some(n)) => TimeDelta::days(n),
            _ => {
                return Err(ApiError::argument(format!(
                    "{name} : valeur illisible « {shown} » (exemples : 2h, 90m, 30d, off)"
                )));
            }
        };
        if span < min || span > max {
            return Err(ApiError::argument(format!(
                "{name} : « {shown} » hors des bornes ({} à {}), ou « off »",
                Self::describe(min),
                Self::describe(max)
            )));
        }
        Ok(Some(span))
    }

    /// « 2 h », « 90 min », « 30 j ».
    pub fn describe(span: TimeDelta) -> String {
        let whole = |unit: TimeDelta| span >= unit && span.num_milliseconds() % unit.num_milliseconds() == 0;
        if whole(TimeDelta::days(1)) {
            format!("{} j", span.num_days())
        } else if whole(TimeDelta::hours(1)) {
            format!("{} h", span.num_hours())
        } else {
            format!("{} min", text::fixed(span.num_milliseconds() as f64 / 60_000.0, 0))
        }
    }

    // ------------------------------------------------------------------ ouverture, renouvellement, fin

    /// Nouvelle session, a chaque connexion aboutie. `after_code` : le code du telephone vient d'etre accepte, l'echeance part d'ici. `remember` : un jeton de
    /// renouvellement est tire (rendu cette seule fois ; seule son empreinte est gardee), sauf si ce serveur refuse « Rester connecté ».
    pub async fn open(
        &self,
        user: &UserRow,
        client: Option<&str>,
        after_code: bool,
        remember: bool,
    ) -> Result<(ApiSessionRow, Option<String>)> {
        let now = (self.now)();
        let mut row = ApiSessionRow {
            id: to_base64url(random::<16>()),
            user_id: user.id,
            client_name: clip(client),
            created_at_utc: now,
            last_seen_utc: now,
            second_factor_at_utc: after_code.then_some(now),
            password_stamp: admin::stamp(user),
            ..Default::default()
        };
        let mut renewal = None;
        if let Some(keep) = self.remember.filter(|_| remember) {
            let secret = random::<32>();
            renewal = Some(format!("{RENEWAL_PREFIX}.{}.{}", row.id, to_base64url(secret)));
            row.renewal_hash = Some(hash(&secret));
            row.renewal_expires_utc = Some(now + keep);
        }
        let mut ctx = self.db.context();
        ctx.add(&mut row).await?;
        self.note(&row, now);
        self.prune(&mut ctx, user.id, now).await;
        Ok((row, renewal))
    }

    /// Session d'un jeton porteur qui se renouvelle : vivante, elle est notee vue ; terminee, `None`. Un jeton sans session (serveur precedent, base restauree)
    /// en recoit une, dont le code se compte depuis l'emission de ce jeton : un poste ouvert pendant la mise a jour garde son echeance, sans en gagner une neuve.
    pub async fn renew(&self, principal: &Principal, user: &UserRow) -> Result<Option<ApiSessionRow>> {
        let now = (self.now)();
        let mut ctx = self.db.context();
        if let Some(sid) = principal.claim(SESSION_CLAIM).filter(|s| !s.is_empty())
            && let Some(mut row) = ctx
                .query::<ApiSessionRow>()
                .filter("`Id` = ?", params![sid])
                .tracked_first()
                .await?
        {
            if row.ended_at_utc.is_some() || row.user_id != user.id {
                return Ok(None);
            }
            row.last_seen_utc = now;
            ctx.update(&mut row).await?;
            self.note(&row, now);
            return Ok(Some(row.into_inner()));
        }
        let mut adopted = ApiSessionRow {
            id: to_base64url(random::<16>()),
            user_id: user.id,
            created_at_utc: issued_at(principal).unwrap_or(now),
            last_seen_utc: now,
            password_stamp: admin::stamp(user),
            ..Default::default()
        };
        ctx.add(&mut adopted).await?;
        self.note(&adopted, now);
        Ok(Some(adopted))
    }

    /// Le code du telephone vient d'etre accepte pour cette session : l'echeance repart d'ici, tout de suite dans ce processus.
    pub async fn code_accepted(&self, sid: &str, client: Option<&str>) -> Result<Option<ApiSessionRow>> {
        let now = (self.now)();
        let mut ctx = self.db.context();
        let Some(mut row) = ctx
            .query::<ApiSessionRow>()
            .filter("`Id` = ?", params![sid])
            .tracked_first()
            .await?
        else {
            return Ok(None);
        };
        if row.ended_at_utc.is_some() {
            return Ok(None);
        }
        row.second_factor_at_utc = Some(now);
        row.last_seen_utc = now;
        if let Some(name) = clip(client) {
            row.client_name = Some(name);
        }
        ctx.update(&mut row).await?;
        self.note(&row, now);
        Ok(Some(row.into_inner()))
    }

    /// Termine une session (« Se déconnecter ») : son jeton de renouvellement est oublie, ses jetons porteurs n'ont plus aucun droit. Vrai si elle vivait.
    pub async fn end(&self, sid: &str) -> Result<bool> {
        let now = (self.now)();
        let ended = self
            .db
            .context()
            .query::<ApiSessionRow>()
            .filter("`Id` = ? AND `EndedAtUtc` IS NULL", params![sid])
            .update("`EndedAtUtc` = ?, `RenewalHash` = NULL, `RenewalExpiresUtc` = NULL", params![now])
            .await?;
        let entry = Entry {
            exists: true,
            ended: true,
            code_since: None,
            read_at: now,
        };
        self.cache.lock().insert(sid.to_owned(), entry);
        Ok(ended == 1)
    }

    // ------------------------------------------------------------------ reprise « Rester connecté »

    /// Jeton de renouvellement presente au demarrage du poste. Valable : session vivante, jeton a l'empreinte gardee et pas expire, compte actif, mot de passe
    /// inchange depuis l'ouverture, « Rester connecté » permis sur ce serveur. Le code du telephone est du : [`ResumeOutcome::CodeRequired`].
    pub async fn check_renewal(&self, renewal_token: &str) -> Result<ResumeCheck> {
        let ended = |session, user, why| {
            Ok(ResumeCheck {
                outcome: ResumeOutcome::Ended,
                session,
                user,
                why,
            })
        };
        let Some((sid, secret)) = read_renewal(renewal_token) else {
            return ended(None, None, "jeton de renouvellement illisible");
        };
        let now = (self.now)();
        let mut ctx = self.db.context();
        let row: Option<ApiSessionRow> = ctx.query().filter("`Id` = ?", params![sid]).first().await?;
        let row = match row {
            Some(row) if known(&row, &secret) => row,
            Some(row) if row.ended_at_utc.is_some() => return ended(None, None, "session terminée"),
            _ => return ended(None, None, "jeton de renouvellement inconnu"),
        };
        let user: Option<UserRow> = ctx.query().filter("`Id` = ?", params![row.user_id]).first().await?;
        let refused = if row.ended_at_utc.is_some() {
            Some("session terminée")
        } else if self.remember.is_none() {
            Some("« Rester connecté » est désactivé sur ce serveur")
        } else if row.renewal_expires_utc.is_none_or(|expires| expires <= now) {
            Some("jeton de renouvellement expiré")
        } else {
            match &user {
                None => Some("compte supprimé"),
                Some(user) if !user.is_enabled => Some("compte désactivé"),
                Some(user) if !fixed_time_equals(admin::stamp(user).as_bytes(), row.password_stamp.as_bytes()) => {
                    Some("mot de passe changé depuis l'ouverture")
                }
                Some(_) => None,
            }
        };
        if let Some(why) = refused {
            return ended(Some(row), user, why);
        }
        let due = self.due_utc(&row).is_some_and(|due| now >= due);
        Ok(ResumeCheck {
            outcome: if due { ResumeOutcome::CodeRequired } else { ResumeOutcome::Resumed },
            session: Some(row),
            user,
            why: "",
        })
    }

    /// Reprise acceptee : la session est vue, son jeton de renouvellement repousse d'une duree pleine (le meme jeton : il n'est jamais rendu deux fois). `None` :
    /// la session s'est terminee entre-temps.
    pub async fn resumed(&self, sid: &str, client: Option<&str>, after_code: bool) -> Result<Option<ApiSessionRow>> {
        let now = (self.now)();
        let mut ctx = self.db.context();
        let Some(mut row) = ctx
            .query::<ApiSessionRow>()
            .filter("`Id` = ?", params![sid])
            .tracked_first()
            .await?
        else {
            return Ok(None);
        };
        if row.ended_at_utc.is_some() {
            return Ok(None);
        }
        row.last_seen_utc = now;
        if after_code {
            row.second_factor_at_utc = Some(now);
        }
        if let Some(keep) = self.remember.filter(|_| row.renewal_hash.is_some()) {
            row.renewal_expires_utc = Some(now + keep);
        }
        if let Some(name) = clip(client) {
            row.client_name = Some(name);
        }
        ctx.update(&mut row).await?;
        self.note(&row, now);
        Ok(Some(row.into_inner()))
    }

    // ------------------------------------------------------------------ etat vu par une requete

    /// Echeance du code de cette session ; `None` quand rien n'est redemande. Toujours en UTC explicite : relue de la base, une date n'a pas de fuseau, et le
    /// poste la lirait en heure locale.
    pub fn due_utc(&self, row: &ApiSessionRow) -> Option<DateTime> {
        let interval = self.reverify_applied()?;
        Some((row.second_factor_at_utc.unwrap_or(row.created_at_utc) + interval).with_kind(DateTimeKind::Utc))
    }

    /// Etat de la session de ce principal. Seuls les jetons porteurs des postes sont concernes. Un jeton sans session connue (serveur precedent, base
    /// restauree) compte son echeance depuis son emission. Base injoignable : le dernier etat connu, sinon vivante.
    pub async fn state(&self, principal: &Principal) -> SessionState {
        if principal.scheme != AuthScheme::Bearer {
            return SessionState::None;
        }
        let now = (self.now)();
        let mut since = None;
        if let Some(sid) = principal.claim(SESSION_CLAIM).filter(|s| !s.is_empty())
            && let Some(entry) = self.entry(sid, now).await.filter(|e| e.exists)
        {
            if entry.ended {
                return SessionState::Ended;
            }
            since = entry.code_since;
        }
        let Some(interval) = self.reverify_applied() else {
            return SessionState::Active;
        };
        match since.or_else(|| issued_at(principal)) {
            Some(since) if now >= since + interval => SessionState::CodeDue,
            _ => SessionState::Active,
        }
    }

    async fn entry(&self, sid: &str, now: DateTime) -> Option<Entry> {
        let known = self.cache.lock().get(sid).copied();
        if let Some(known) = known
            && now - known.read_at < Self::CACHE_TTL
            && now >= known.read_at
        {
            return Some(known);
        }
        let read = self
            .db
            .context()
            .query::<ApiSessionRow>()
            .filter("`Id` = ?", params![sid])
            .first()
            .await;
        match read {
            Ok(row) => {
                let entry = row.map_or(
                    Entry {
                        exists: false,
                        ended: false,
                        code_since: None,
                        read_at: now,
                    },
                    |row| Entry::of(&row, now),
                );
                self.keep(sid, entry, now);
                Some(entry)
            }
            Err(error) => {
                // Base injoignable : l'etat connu continue de valoir ; sans etat connu, la session vit. Jamais une coupure parce que la base ne repond pas.
                tracing::warn!(
                    "Session {} non relue ({}) : le dernier etat connu reste valable",
                    text::truncate(sid, 6),
                    db_error_name(&error)
                );
                known
            }
        }
    }

    fn note(&self, row: &ApiSessionRow, now: DateTime) {
        self.keep(&row.id, Entry::of(row, now), now);
    }

    fn keep(&self, sid: &str, entry: Entry, now: DateTime) {
        let mut cache = self.cache.lock();
        cache.insert(sid.to_owned(), entry);
        if cache.len() > 10_000 {
            cache.retain(|_, e| now - e.read_at < Self::CACHE_TTL);
        }
    }

    /// Sessions de ce compte terminees, expirees ou abandonnees depuis [`RETENTION`](Self::RETENTION) : elles quittent la base.
    async fn prune(&self, ctx: &mut RadioDbContext, user_id: i32, now: DateTime) {
        let cutoff = now - Self::RETENTION;
        let done = ctx
            .query::<ApiSessionRow>()
            .filter("`UserId` = ?", params![user_id])
            .filter(
                "(`EndedAtUtc` IS NOT NULL AND `EndedAtUtc` < ?) OR (`RenewalHash` IS NULL AND `LastSeenUtc` < ?) OR (`RenewalExpiresUtc` IS NOT NULL AND `RenewalExpiresUtc` < ?)",
                params![cutoff, cutoff, cutoff],
            )
            .delete()
            .await;
        if let Err(error) = done {
            tracing::warn!("Nettoyage des sessions du compte {user_id} : {}", db_error_name(&error));
        }
    }
}

fn issued_at(principal: &Principal) -> Option<DateTime> {
    from_unix_seconds(principal.claim(ISSUED_CLAIM)?.parse().ok()?)
}

/// « rs1.<session>.<secret> » : la session pour trouver la ligne, 256 bits de secret dont seule l'empreinte est gardee.
fn read_renewal(token: &str) -> Option<(&str, Vec<u8>)> {
    if token.len() > 256 {
        return None;
    }
    let mut parts = token.trim().split('.');
    let (prefix, sid, secret) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || prefix != RENEWAL_PREFIX || sid.is_empty() || sid.len() > 32 {
        return None;
    }
    let secret = from_base64url(secret).filter(|s| s.len() == 32)?;
    Some((sid, secret))
}

/// Le secret presente est celui de cette session.
fn known(row: &ApiSessionRow, secret: &[u8]) -> bool {
    row.renewal_hash
        .as_deref()
        .is_some_and(|stored| fixed_time_equals(hash(secret).as_bytes(), stored.as_bytes()))
}

fn hash(secret: &[u8]) -> String {
    hex_upper(&Sha256::digest(secret))
}

fn clip(client: Option<&str>) -> Option<String> {
    client
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| text::truncate(c, 128).to_owned())
}
