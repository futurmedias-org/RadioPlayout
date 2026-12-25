//! Porte de `Security/UserService.cs`.

use std::collections::{BTreeSet, HashMap};

use indexmap::IndexSet;
use radio_contracts::permission_catalog::{self, APPLICATIONS_PREFIX};
use radio_contracts::{AccountAccess, DateTime, PermissionRuleDto, PermissionScope, UserDto, UserUpsertRequest, legacy_roles, perm, text};
use radio_server_data::{
    DbError, RadioDb, RadioDbContext, ServerSettingRow, Station, Tracked, UserPermissionRow, UserRecoveryCodeRow, UserRow, UserTotpRow,
    iam_accounts, params, transaction,
};

use super::password;
use super::totp_service::TotpAccountState;
use crate::error::{ApiError, Result};
use crate::support::{Lock, random};

/// Cle de la ligne qui sert de verrou aux modifications de comptes.
const LOCK_KEY: &str = "iam.verrou";

/// Resultat d'une modification de compte : le compte, le texte d'audit (avant, apres, sans secret), et si ses droits ont change.
#[derive(Debug, Clone)]
pub struct UserChange {
    pub user: UserDto,
    pub summary: String,
    pub rights_changed: bool,
}

type Listener = Box<dyn Fn(i32) + Send + Sync>;

/// Comptes de l'API : PBKDF2-SHA256, regles de droits (ADR-0059). Toute modification d'un compte passe par [`change`](Self::change) : garde anti-escalade,
/// regle du dernier super administrateur, verrou qui tient face aux requetes simultanees, y compris sur plusieurs processus, et texte d'audit avant et apres,
/// jamais de secret.
pub struct UserService {
    db: RadioDb,
    changed: Lock<Vec<Listener>>,
}

impl UserService {
    /// Longueur maximale acceptee par les formulaires de l'administration web.
    pub const MAX_PASSWORD_LENGTH: usize = 256;

    pub fn new(db: &RadioDb) -> Self {
        Self {
            db: db.clone(),
            changed: Lock::new(Vec::new()),
        }
    }

    /// Un compte vient de changer : le cache des droits de ce processus l'oublie tout de suite. Les autres le voient a l'expiration de leur cache.
    pub fn on_changed(&self, listener: impl Fn(i32) + Send + Sync + 'static) {
        self.changed.lock().push(Box::new(listener));
    }

    fn notify(&self, user_id: i32) {
        for listener in self.changed.lock().iter() {
            listener(user_id);
        }
    }

    pub fn hash(password: &str) -> String {
        password::hash(password)
    }

    pub fn verify(password: &str, stored: &str) -> bool {
        password::verify(password, stored)
    }

    /// Verifications de mot de passe faites par ce processus.
    #[cfg(feature = "testing")]
    pub fn verifications() -> u64 {
        password::VERIFICATIONS.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Mot de passe d'un compte actif, sans rien ecrire : la connexion n'est faite qu'une fois le second facteur franchi ([`touch_login`](Self::touch_login)).
    /// `None` si le compte est inconnu, desactive ou le mot de passe faux ; le temps de reponse ne dit pas lequel.
    pub async fn check_password(&self, username: &str, password: &str) -> Result<Option<UserRow>> {
        let user = self.by_name(&mut self.db.context(), username).await?.filter(|u| u.is_enabled);
        let good = password::verify_async(password, user.as_ref().map(|u| u.password_hash.as_str())).await;
        Ok(user.filter(|_| good))
    }

    async fn by_name(&self, ctx: &mut RadioDbContext, username: &str) -> std::result::Result<Option<UserRow>, DbError> {
        ctx.query().filter("`Username` = ?", params![username]).first().await
    }

    /// Note la connexion : date de derniere connexion du compte, relue par `user`.
    pub async fn touch_login(&self, user: &mut UserRow) -> Result<()> {
        let now = DateTime::utc_now();
        self.db
            .context()
            .query::<UserRow>()
            .filter("`Id` = ?", params![user.id])
            .update("`LastLoginUtc` = ?", params![now])
            .await?;
        user.last_login_utc = Some(now);
        Ok(())
    }

    /// Efface le second facteur d'un compte, codes de secours compris : il s'enrolera de nouveau a sa prochaine connexion par mot de passe (ADR-0056). Ne coupe
    /// aucune session ouverte : un poste a l'antenne continue. Faux si le compte n'avait rien a effacer ; `InvalidOperation` si le compte n'existe pas.
    pub async fn reset_totp(&self, username: &str) -> Result<bool> {
        let mut ctx = self.db.context();
        let Some(user) = self.by_name(&mut ctx, username).await? else {
            return Err(ApiError::invalid(format!("Compte inconnu : {username}")));
        };
        let removed = transaction!(ctx, {
            let phone = ctx.query::<UserTotpRow>().filter("`UserId` = ?", params![user.id]).delete().await?;
            let codes = ctx
                .query::<UserRecoveryCodeRow>()
                .filter("`UserId` = ?", params![user.id])
                .delete()
                .await?;
            Ok::<_, DbError>(phone + codes)
        })?;
        Ok(removed > 0)
    }

    /// Etat de la double authentification de tous les comptes, par identifiant de compte ; un compte absent n'a rien de commence.
    pub async fn totp_states(&self) -> Result<HashMap<i32, TotpAccountState>> {
        let mut ctx = self.db.context();
        let rows: Vec<(i32, Option<DateTime>)> = ctx.query::<UserTotpRow>().columns("`UserId`, `ConfirmedAtUtc`").await?;
        let left: HashMap<i32, i32> = ctx
            .rows::<(i32, i32)>(
                "SELECT `UserId`, COUNT(*) FROM `UserRecoveryCodes` WHERE `UsedAtUtc` IS NULL GROUP BY `UserId`",
                &[],
            )
            .await?
            .into_iter()
            .collect();
        Ok(rows
            .into_iter()
            .map(|(id, confirmed_at_utc)| {
                let state = TotpAccountState {
                    confirmed: confirmed_at_utc.is_some(),
                    pending: confirmed_at_utc.is_none(),
                    confirmed_at_utc,
                    recovery_codes_left: left.get(&id).copied().unwrap_or(0),
                };
                (id, state)
            })
            .collect())
    }

    /// Cree ou met a jour un compte (voir [`change`](Self::change)).
    pub async fn upsert(&self, req: &UserUpsertRequest, actor: Option<&str>) -> Result<UserDto> {
        Ok(self.change(req, actor).await?.user)
    }

    /// Cree ou met a jour un compte, en une transaction sous verrou. `actor` : le compte qui agit (API, administration web), relu en base : il doit detenir le
    /// droit de ce qu'il change ([`ApiError::Permission`]), n'accorde que ce qu'il detient ([`ApiError::Escalation`]) et ne touche ni a ses propres droits ni a
    /// sa propre activation. Sans acteur (ligne de commande du serveur), seule la regle du dernier super administrateur s'applique.
    pub async fn change(&self, req: &UserUpsertRequest, actor: Option<&str>) -> Result<UserChange> {
        if req.username.trim().is_empty() || text::len(&req.username) > 64 {
            return Err(ApiError::argument("Nom d'utilisateur obligatoire (64 caractères max)."));
        }
        let requested_rules = match &req.rules {
            Some(rules) => Some(permission_catalog::normalize(rules).map_err(|e| ApiError::argument(e.0))?),
            None => None,
        };
        let password = req.password.as_deref().filter(|p| !p.is_empty());
        // Le hachage est long : fait avant de prendre le verrou, et une seule fois si la transaction se rejoue.
        let password_hash = match password.filter(|p| text::len(p) >= 8) {
            Some(password) => Some(password::hash_async(password).await),
            None => None,
        };
        // Compte cree ou change par une image plus ancienne : repris avant toute decision, sinon ses droits sembleraient vides et le drapeau absent.
        iam_accounts::migrate(&self.db).await?;
        self.ensure_lock_row().await?;
        let mut ctx = self.db.context();
        let change = transaction!(ctx, {
            take_lock(&mut ctx).await?;
            let actor_access = match actor {
                None => AccountAccess::SUPER,
                Some(actor) => load_access(&mut ctx, actor).await?,
            };
            let before = self.by_name(&mut ctx, &req.username).await?;
            let creating = before.is_none();
            let before_rows = match &before {
                Some(user) => iam_accounts::rules(&mut ctx, user.id).await?,
                None => Vec::new(),
            };
            let before_rules: Vec<PermissionRuleDto> = before_rows.iter().map(iam_accounts::to_dto).collect();
            let before_super = before.as_ref().is_some_and(|u| u.is_super_admin);
            let before_enabled = before.as_ref().is_some_and(|u| u.is_enabled);
            let before_display = before.as_ref().map_or(String::new(), |u| u.display_name.clone());

            // Droits voulus : les regles demandees ; sinon les anciens role et stations du raccourci, seulement s'ils changent (un poste de moins de 1.21
            // renvoie toujours ce qu'il a lu).
            let mut next_rules = before_rules.clone();
            let mut next_super = before_super;
            let legacy_stations: Vec<String> = req
                .allowed_stations
                .iter()
                .flatten()
                .map(|s| text::upper(s.trim()))
                .filter(|s| !s.is_empty())
                .collect();
            if let Some(rules) = &requested_rules {
                next_rules = rules.clone();
                next_super = req.is_super_admin.unwrap_or(before_super);
            } else if let Some(only_flag) = req.is_super_admin {
                next_super = only_flag;
            } else if before
                .as_ref()
                .is_none_or(|u| u.role != req.role || !same_stations(&u.allowed_stations, &legacy_stations))
            {
                next_super = legacy_roles::is_super_admin(req.role, Some(&legacy_stations));
                next_rules = if next_super {
                    Vec::new()
                } else {
                    legacy_roles::rules(req.role, Some(&legacy_stations))
                };
            }
            // Un super administrateur n'a pas besoin de regles, mais les siennes restent si on les lui donne : retirer le drapeau les rend effectives.
            let rights_changed = if creating {
                !next_rules.is_empty() || next_super
            } else {
                next_super != before_super || rule_texts(&before_rules) != rule_texts(&next_rules)
            };
            let display = if text::is_blank(Some(&req.display_name)) {
                &req.username
            } else {
                &req.display_name
            };
            let profile_changed = !creating && (before_enabled != req.is_enabled || before_display != *display);
            let password_changed = password.is_some();
            // Le nom de la ligne compte aussi : MariaDB retrouve un compte sans regarder les accents ni les espaces de fin.
            let own_account = actor.is_some_and(|actor| {
                text::eq_ignore_case(actor, &req.username) || before.as_ref().is_some_and(|u| text::eq_ignore_case(actor, &u.username))
            });

            if actor.is_some() {
                if own_account && !req.is_enabled {
                    return Err(ApiError::invalid("Vous ne pouvez pas désactiver votre propre compte."));
                }
                if own_account && rights_changed {
                    return Err(ApiError::invalid(
                        "Vous ne pouvez pas changer vos propres droits : demandez-le à un autre compte.",
                    ));
                }
                for (needed, permission) in [
                    (creating, perm::COMPTES_CREER),
                    (profile_changed, perm::COMPTES_MODIFIER),
                    (rights_changed, perm::COMPTES_DROITS),
                    (password_changed && !creating, perm::COMPTES_SECURITE),
                ] {
                    if needed {
                        need(&actor_access, permission)?;
                    }
                }
                if !actor_access.is_super_admin {
                    let stations = station_codes(&mut ctx).await?;
                    if before_super || next_super {
                        return Err(ApiError::Escalation(
                            "Seul un super administrateur peut modifier un super administrateur, ou accorder ce drapeau.".into(),
                        ));
                    }
                    // Prendre un compte plus large par son mot de passe reviendrait a s'accorder ses droits.
                    let holds = |rules: &Vec<PermissionRuleDto>| AccountAccess::new(true, false, rules.clone());
                    if password_changed
                        && !creating
                        && !own_account
                        && !forbidden_grants(&actor_access, &AccountAccess::NONE, &holds(&before_rules), &stations).is_empty()
                    {
                        return Err(ApiError::Escalation(
                            "Ce compte détient des droits que vous n'avez pas : vous ne pouvez pas réinitialiser son mot de passe.".into(),
                        ));
                    }
                    let forbidden = forbidden_grants(&actor_access, &holds(&before_rules), &holds(&next_rules), &stations);
                    if !forbidden.is_empty() {
                        let shown = forbidden[..forbidden.len().min(12)].join(", ");
                        let more = forbidden.len().saturating_sub(12);
                        let rest = if more > 0 { format!(" et {more} autres") } else { String::new() };
                        return Err(ApiError::Escalation(format!(
                            "Vous ne pouvez accorder que ce que vous détenez. Refusé : {shown}{rest}."
                        )));
                    }
                }
            }

            // Dernier super administrateur actif : compte sous le verrou, deux requetes simultanees ne peuvent pas retirer les deux derniers.
            if let Some(user) = &before
                && before_super
                && before_enabled
                && (!next_super || !req.is_enabled)
                && !another_super_admin(&mut ctx, user.id).await?
            {
                return Err(ApiError::invalid(
                    "Impossible de retirer ce drapeau ou de désactiver le dernier super administrateur actif.",
                ));
            }

            if password_changed && password_hash.is_none() {
                return Err(ApiError::argument(if creating {
                    "Mot de passe de 8 caractères minimum pour un nouveau compte."
                } else {
                    "Mot de passe de 8 caractères minimum."
                }));
            }
            let apply = |user: &mut UserRow| {
                if let Some(hash) = &password_hash {
                    user.password_hash = hash.clone();
                }
                user.display_name = display.clone();
                user.is_enabled = req.is_enabled;
                user.is_super_admin = next_super;
            };
            let mut user = match before {
                Some(user) => {
                    let mut user = Tracked::new(user);
                    apply(&mut user);
                    ctx.update(&mut user).await?;
                    user
                }
                None => {
                    if password_hash.is_none() {
                        return Err(ApiError::argument("Mot de passe de 8 caractères minimum pour un nouveau compte."));
                    }
                    let mut user = UserRow {
                        username: req.username.trim().to_owned(),
                        ..Default::default()
                    };
                    apply(&mut user);
                    ctx.add(&mut user).await?;
                    Tracked::new(user)
                }
            };

            if rights_changed || creating {
                if rights_changed {
                    ctx.query::<UserPermissionRow>()
                        .filter("`UserId` = ?", params![user.id])
                        .delete()
                        .await?;
                    let mut rows: Vec<_> = next_rules.iter().map(|r| iam_accounts::to_row(user.id, r)).collect();
                    ctx.add_range(&mut rows).await?;
                }
                // Colonnes historiques : ce que relira une image plus ancienne, jamais plus que les regles.
                let access = AccountAccess::new(true, next_super, next_rules.clone());
                let (role, stations) = legacy_roles::deduce(&access, &station_codes(&mut ctx).await?);
                user.role = role;
                user.allowed_stations = stations.join(",");
                user.iam_stamp = Some(iam_accounts::stamp(user.role, Some(&user.allowed_stations)));
                ctx.update(&mut user).await?;
            }
            let was = Before {
                enabled: before_enabled,
                display: &before_display,
                is_super: before_super,
                rules: &before_rules,
            };
            let summary = describe_change(&user, creating, &was, &next_rules, password_changed);
            Ok(UserChange {
                user: to_dto(&user, next_rules),
                summary,
                rights_changed,
            })
        })?;
        self.notify(change.user.id);
        Ok(change)
    }

    /// Droits d'un compte relus en base, par son nom ; aucun s'il n'existe pas.
    pub async fn access_of_name(&self, username: &str) -> Result<AccountAccess> {
        load_access(&mut self.db.context(), username).await
    }

    /// Droits d'un compte relus en base, pour une decision : jamais depuis un cache.
    pub async fn access_of(&self, user_id: i32) -> Result<AccountAccess> {
        let mut ctx = self.db.context();
        let row: Option<UserRow> = ctx.query().filter("`Id` = ?", params![user_id]).first().await?;
        access_of_row(&mut ctx, row).await
    }

    /// La ligne du verrou existe : creee a part de la transaction, deux processus au tout premier demarrage ne se bloquent pas.
    async fn ensure_lock_row(&self) -> Result<()> {
        let mut ctx = self.db.context();
        if ctx.query::<ServerSettingRow>().filter("`Key` = ?", params![LOCK_KEY]).any().await? {
            return Ok(());
        }
        let mut row = ServerSettingRow {
            key: LOCK_KEY.into(),
            value: String::new(),
            ..Default::default()
        };
        match ctx.add(&mut row).await {
            // Un autre processus vient de la creer.
            Ok(()) | Err(DbError::Update(_)) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Change le mot de passe d'un compte apres verification de l'actuel (« Mon compte » de l'administration web, ADR-0044). Mot de passe actuel faux ou nouveau
    /// trop court : `Argument` ; compte inconnu ou desactive : `InvalidOperation`.
    pub async fn change_password(&self, user_id: i32, current: &str, new: &str) -> Result<()> {
        if text::len(new) < 8 {
            return Err(ApiError::argument("Nouveau mot de passe de 8 caractères minimum."));
        }
        if text::len(new) > Self::MAX_PASSWORD_LENGTH {
            return Err(ApiError::argument(format!(
                "Mot de passe de {} caractères au plus.",
                Self::MAX_PASSWORD_LENGTH
            )));
        }
        let mut ctx = self.db.context();
        let Some(mut user) = ctx.query::<UserRow>().filter("`Id` = ?", params![user_id]).tracked_first().await? else {
            return Err(ApiError::invalid("Compte inconnu."));
        };
        if !user.is_enabled {
            return Err(ApiError::invalid("Compte désactivé."));
        }
        if !password::verify_async(current, Some(&user.password_hash)).await {
            return Err(ApiError::argument("Mot de passe actuel incorrect."));
        }
        if password::verify_async(new, Some(&user.password_hash)).await {
            return Err(ApiError::argument("Le nouveau mot de passe doit être différent de l'actuel."));
        }
        user.password_hash = password::hash_async(new).await;
        ctx.update(&mut user).await?;
        Ok(())
    }

    pub async fn list(&self) -> Result<Vec<UserDto>> {
        let mut ctx = self.db.context();
        let rules = iam_accounts::all_rules(&mut ctx).await?;
        let users: Vec<UserRow> = ctx.query().order_by("`Username`").to_list().await?;
        Ok(users
            .iter()
            .map(|u| to_dto(u, rules.get(&u.id).into_iter().flatten().map(iam_accounts::to_dto).collect()))
            .collect())
    }

    /// Le compte tel que le voit un poste : ses regles relues en base.
    pub async fn dto(&self, user: &UserRow) -> Result<UserDto> {
        let rules = iam_accounts::rules(&mut self.db.context(), user.id).await?;
        Ok(to_dto(user, rules.iter().map(iam_accounts::to_dto).collect()))
    }

    pub async fn get(&self, id: i32) -> Result<Option<UserRow>> {
        Ok(self.db.context().query().filter("`Id` = ?", params![id]).first().await?)
    }

    /// Supprime un compte, sous le verrou des comptes : ni le sien, ni le dernier super administrateur actif (`InvalidOperation`), ni un super administrateur
    /// quand on n'en est pas un. Faux si le compte n'existe pas.
    pub async fn delete(&self, username: &str, actor: Option<&str>) -> Result<bool> {
        iam_accounts::migrate(&self.db).await?;
        self.ensure_lock_row().await?;
        let mut ctx = self.db.context();
        let deleted = transaction!(ctx, {
            take_lock(&mut ctx).await?;
            let Some(user) = self.by_name(&mut ctx, username).await? else {
                return Ok(None);
            };
            if let Some(actor) = actor {
                if text::eq_ignore_case(actor, &user.username) {
                    return Err(ApiError::invalid("Vous ne pouvez pas supprimer votre propre compte."));
                }
                let access = load_access(&mut ctx, actor).await?;
                need(&access, perm::COMPTES_SUPPRIMER)?;
                if user.is_super_admin && !access.is_super_admin {
                    return Err(ApiError::Escalation(
                        "Seul un super administrateur peut supprimer un super administrateur.".into(),
                    ));
                }
            }
            if user.is_super_admin && user.is_enabled && !another_super_admin(&mut ctx, user.id).await? {
                return Err(ApiError::invalid("Impossible de supprimer le dernier super administrateur actif."));
            }
            ctx.remove(&user).await?;
            Ok(Some(user.id))
        })?;
        if let Some(id) = deleted {
            self.notify(id);
        }
        Ok(deleted.is_some())
    }

    pub async fn count(&self) -> Result<i64> {
        Ok(self.db.context().query::<UserRow>().count().await?)
    }

    /// Genere un mot de passe lisible (premier administrateur).
    pub fn generate_password(length: usize) -> String {
        const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        // Les octets au-dela du dernier multiple de l'alphabet sont rejetes : chaque lettre a la meme chance.
        let limit = 256 - 256 % ALPHABET.len();
        std::iter::repeat_with(random::<32>)
            .flatten()
            .map(usize::from)
            .filter(|b| *b < limit)
            .map(|b| char::from(ALPHABET[b % ALPHABET.len()]))
            .take(length)
            .collect()
    }
}

pub fn to_dto(u: &UserRow, rules: Vec<PermissionRuleDto>) -> UserDto {
    UserDto {
        id: u.id,
        username: u.username.clone(),
        display_name: u.display_name.clone(),
        role: u.role,
        is_enabled: u.is_enabled,
        allowed_stations: iam_accounts::stations(Some(&u.allowed_stations)),
        last_login_utc: u.last_login_utc,
        is_super_admin: Some(u.is_super_admin),
        rules: Some(rules),
    }
}

/// Ce que ce changement accorderait de neuf et que l'acteur ne detient pas, par libelle. La comparaison porte sur les droits effectifs, pas sur les lignes :
/// retirer un refus accorde autant qu'ajouter une autorisation, et un joker vaut tout ce qu'il couvre. Un droit donne pour toutes les stations demande de le
/// detenir partout. Ce que le compte avait deja ne compte pas : modifier le reste d'un compte plus large reste possible.
pub fn forbidden_grants(actor: &AccountAccess, before: &AccountAccess, after: &AccountAccess, stations: &[impl AsRef<str>]) -> Vec<String> {
    let rules = || before.rules.iter().chain(&after.rules).chain(&actor.rules);
    let named: IndexSet<String> = stations
        .iter()
        .map(AsRef::as_ref)
        .chain(rules().filter_map(|r| r.station.as_deref()))
        .map(text::upper)
        .collect();
    let scopes: Vec<Option<&str>> = std::iter::once(None).chain(named.iter().map(|s| Some(s.as_str()))).collect();
    let applications: IndexSet<&str> = rules()
        .map(|r| r.pattern.as_str())
        .filter(|p| p.starts_with(APPLICATIONS_PREFIX))
        .collect();
    let catalog = permission_catalog::all()
        .iter()
        .map(|p| (p.code.as_str(), p.scope == PermissionScope::Server));
    let mut forbidden = Vec::new();
    for (code, server_wide) in catalog.chain(applications.into_iter().map(|a| (a, true))) {
        let scopes = if server_wide { &scopes[..1] } else { &scopes[..] };
        let refused = scopes
            .iter()
            .any(|scope| after.can(code, *scope) && !before.can(code, *scope) && !actor.holds_for_grant(code, *scope));
        if refused {
            forbidden.push(if code.ends_with(".*") {
                "toutes les applications".to_owned()
            } else {
                permission_catalog::label_of(code)
            });
        }
    }
    forbidden
}

fn need(actor: &AccountAccess, permission: &'static str) -> Result<()> {
    if actor.can(permission, None) {
        Ok(())
    } else {
        Err(ApiError::Permission(permission))
    }
}

async fn load_access(ctx: &mut RadioDbContext, username: &str) -> Result<AccountAccess> {
    let row = ctx
        .query::<UserRow>()
        .filter("LOWER(`Username`) = ?", params![username.to_lowercase()])
        .first()
        .await?;
    access_of_row(ctx, row).await
}

async fn access_of_row(ctx: &mut RadioDbContext, row: Option<UserRow>) -> Result<AccountAccess> {
    let Some(row) = row else { return Ok(AccountAccess::NONE) };
    let rules = iam_accounts::rules(ctx, row.id).await?;
    Ok(iam_accounts::access(Some(&row), &rules))
}

async fn station_codes(ctx: &mut RadioDbContext) -> Result<Vec<String>> {
    Ok(ctx.query::<Station>().columns("`Code`").await?)
}

async fn another_super_admin(ctx: &mut RadioDbContext, user_id: i32) -> Result<bool> {
    Ok(ctx
        .query::<UserRow>()
        .filter("`IsSuperAdmin` AND `IsEnabled` AND `Id` <> ?", params![user_id])
        .any()
        .await?)
}

/// Prend le verrou des comptes jusqu'a la fin de la transaction : une ecriture sur une ligne fixe. MariaDB pose un verrou de ligne, SQLite le verrou
/// d'ecriture ; le suivant attend. Pas de lecture avant : elle verrait un etat perime.
async fn take_lock(ctx: &mut RadioDbContext) -> Result<()> {
    ctx.query::<ServerSettingRow>()
        .filter("`Key` = ?", params![LOCK_KEY])
        .update("`UpdatedAtUtc` = ?", params![DateTime::utc_now()])
        .await?;
    Ok(())
}

fn same_stations(csv: &str, stations: &[String]) -> bool {
    let current = iam_accounts::stations(Some(csv));
    current.len() == stations.len() && current.iter().zip(stations).all(|(a, b)| text::eq_ignore_case(a, b))
}

/// Regles triees, pour les comparer sans tenir compte de leur ordre.
fn rule_texts(rules: &[PermissionRuleDto]) -> Vec<String> {
    let mut texts: Vec<String> = rules.iter().map(permission_catalog::rule_text).collect();
    texts.sort_by(|a, b| text::cmp_ordinal(a, b));
    texts
}

struct Before<'a> {
    enabled: bool,
    display: &'a str,
    is_super: bool,
    rules: &'a [PermissionRuleDto],
}

/// Texte d'audit : ce qui etait avant, ce qui est apres (l'appelant ecrit qui). Jamais de mot de passe, seulement le fait qu'il a change.
fn describe_change(user: &UserRow, creating: bool, before: &Before<'_>, after: &[PermissionRuleDto], password_changed: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if creating {
        parts.push("création".into());
    }
    if !creating && before.display != user.display_name {
        parts.push(format!("nom : « {} » → « {} »", before.display, user.display_name));
    }
    if !creating && before.enabled != user.is_enabled {
        let change = if user.is_enabled {
            "désactivé → actif"
        } else {
            "actif → désactivé"
        };
        parts.push(change.into());
    }
    if before.is_super != user.is_super_admin {
        let change = if user.is_super_admin {
            "super administrateur : non → oui"
        } else {
            "super administrateur : oui → non"
        };
        parts.push(change.into());
    }
    let old: BTreeSet<String> = rule_texts(before.rules).into_iter().collect();
    let new: BTreeSet<String> = rule_texts(after).into_iter().collect();
    let added: Vec<&str> = new.difference(&old).map(String::as_str).collect();
    let removed: Vec<&str> = old.difference(&new).map(String::as_str).collect();
    if !added.is_empty() || !removed.is_empty() {
        parts.push(format!("règles : {} → {}", before.rules.len(), after.len()));
        if !added.is_empty() {
            parts.push(format!("ajoutées : {}", added.join(", ")));
        }
        if !removed.is_empty() {
            parts.push(format!("retirées : {}", removed.join(", ")));
        }
    }
    if password_changed {
        parts.push("mot de passe modifié".into());
    }
    if parts.is_empty() {
        parts.push("aucun changement".into());
    }
    format!("{} : {}", user.username, parts.join(" ; "))
}
