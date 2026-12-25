//! Un compte : profil et activation ; droits par categorie, permission par permission, avec des exceptions par station ; copie depuis un autre compte ; resume de ce
//! qu'il peut faire reellement ; reinitialisation du mot de passe et du telephone ; suppression. Chaque formulaire demande son droit, et les regles sont celles de
//! [`UserService`] : on n'accorde que ce qu'on detient, jamais ses propres droits ni sa propre desactivation, jamais le dernier super administrateur actif, et un
//! super administrateur ne se touche que par un autre.

use std::collections::HashMap;

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::{AccountAccess, PermissionCategory, UserDto, UserUpsertRequest, perm, permission_catalog, text};
use radio_server_core::administration::StationAdminService;

use super::{AccessSummaryView, refusal};
use crate::admin::frame::{Frame, Head, audit, done, fail, refused, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::permission_form::{self as form, PermissionBlockView, StationName};
use crate::admin::ui;
use crate::admin_operations::user_audit_text;
use crate::error::Result;
use crate::http::url::escape;
use crate::http::{Ctx, Failure, Reply, empty};
use crate::security::{TotpAccountState, UserService};

pub(super) static PAGE: Page = Page::new(
    "/admin/comptes/{username}",
    PageDecision::Need(&[perm::COMPTES_VOIR]),
    &[
        Handler::GET,
        Handler::post("save").need(&[perm::COMPTES_MODIFIER]),
        Handler::post("rights").need(&[perm::COMPTES_DROITS]),
        Handler::post("copy").need(&[perm::COMPTES_DROITS]),
        Handler::post("password").need(&[perm::COMPTES_SECURITE]),
        Handler::post("totpreset").need(&[perm::COMPTES_SECURITE]),
        Handler::post("delete").need(&[perm::COMPTES_SUPPRIMER]),
    ],
);

const LIST: &str = "/admin/comptes";

#[derive(Template)]
#[template(path = "admin/compte.html")]
struct View {
    p: Frame,
    a: UserDto,
    is_self: bool,
    is_super_admin: bool,
    can_edit_profile: bool,
    /// Pourquoi les droits ne se changent pas d'ici.
    rights_locked: Option<&'static str>,
    summary: AccessSummaryView,
    blocks: Vec<PermissionBlockView>,
    copy_sources: Vec<UserDto>,
    totp_required: bool,
    totp: Option<TotpAccountState>,
}

/// Le compte de la page, et ce qu'il faut pour le changer.
struct Loaded {
    account: UserDto,
    access: AccountAccess,
    others: Vec<UserDto>,
    stations: Vec<StationName>,
    /// Le catalogue de ce serveur : avec une entree par application declaree.
    catalog: Vec<PermissionCategory>,
    is_self: bool,
    back: String,
}

impl Loaded {
    async fn read(ctx: &Ctx) -> std::result::Result<Self, Failure> {
        let name = ctx.route_value("username");
        let mut accounts = ctx.users.list().await?;
        let Some(at) = accounts.iter().position(|a| text::eq_ignore_case(&a.username, name)) else {
            return Err(empty(StatusCode::NOT_FOUND).into());
        };
        let account = accounts.remove(at);
        let stations = StationAdminService::new(&ctx.context.db).list().await?;
        Ok(Self {
            access: account.access(),
            is_self: text::eq_ignore_case(&account.username, ctx.user()?.user_name()),
            back: format!("{LIST}/{}", escape(&account.username)),
            others: accounts,
            stations: stations.into_iter().map(|s| (s.code, s.name)).collect(),
            catalog: match &ctx.oidc {
                Some(oidc) => oidc.catalog(),
                None => permission_catalog::categories().to_vec(),
            },
            account,
        })
    }

    fn locked(&self, ctx: &Ctx) -> Option<&'static str> {
        if !ctx.rights.can_anywhere(perm::COMPTES_DROITS) {
            Some("Votre compte n'a pas le droit de changer les droits des comptes.")
        } else if self.is_self {
            Some("Ce sont vos propres droits : demandez à un autre compte de les changer.")
        } else if self.access.is_super_admin && !ctx.rights.is_super_admin {
            Some("Seul un super administrateur peut modifier un super administrateur.")
        } else {
            None
        }
    }

    /// Une demande qui laisse le compte tel quel.
    fn unchanged(&self) -> UserUpsertRequest {
        let a = &self.account;
        UserUpsertRequest {
            username: a.username.clone(),
            display_name: a.display_name.clone(),
            password: None,
            role: a.role,
            is_enabled: a.is_enabled,
            is_super_admin: a.is_super_admin,
            rules: a.rules.clone(),
            ..Default::default()
        }
    }
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let page = Loaded::read(&ctx).await?;
    match ctx.handler {
        "save" => save(ctx, page).await,
        "rights" | "copy" => {
            if let Some(locked) = page.locked(&ctx) {
                let details = format!("{} : droits refusés ({locked})", page.account.username);
                refused(&ctx, "user.upsert", None, &details).await;
                return fail(&ctx, locked, &page.back).await;
            }
            if ctx.handler == "rights" {
                rights(ctx, page).await
            } else {
                copy(ctx, page).await
            }
        }
        "password" => password(ctx, page).await,
        "totpreset" => reset_totp(ctx, page).await,
        "delete" => delete(ctx, page).await,
        _ => render(ctx, page).await,
    }
}

async fn render(ctx: Ctx, page: Loaded) -> Reply {
    let rights_locked = page.locked(&ctx);
    let back = page.back.clone();
    let Loaded {
        account,
        access,
        others,
        stations,
        catalog,
        ..
    } = page;
    let codes: Vec<String> = stations.iter().map(|(code, _)| code.clone()).collect();
    let head = Head::new(format!("Compte « {} »", account.username), "comptes").back(LIST, "Tous les comptes");
    let mut frame = Frame::new(&ctx, head).await?;
    frame.bare.at(&back);
    let view = View {
        p: frame,
        is_self: page.is_self,
        is_super_admin: access.is_super_admin,
        can_edit_profile: ctx.rights.can_anywhere(perm::COMPTES_MODIFIER) && (ctx.rights.is_super_admin || !access.is_super_admin),
        rights_locked,
        summary: AccessSummaryView::new("Ce que ce compte peut faire", &access, &codes, Some(&catalog), None),
        blocks: form::build(account.rules.as_deref().unwrap_or_default(), &catalog, &stations, &ctx.rights),
        copy_sources: others.into_iter().filter(|a| a.is_super_admin != Some(true)).collect(),
        totp_required: ctx.totp.required(),
        totp: ctx.users.totp_states().await?.remove(&account.id),
        a: account,
    };
    show(StatusCode::OK, &view)
}

/// Le profil seul : nom et activation. Les droits ont leur formulaire.
async fn save(ctx: Ctx, page: Loaded) -> Reply {
    let input = ctx.input();
    let username = &page.account.username;
    let request = UserUpsertRequest {
        display_name: input.text("DisplayNameInput").map_or(username.as_str(), str::trim).to_owned(),
        is_enabled: page.is_self || input.flag("EnabledInput"),
        ..page.unchanged()
    };
    apply(&ctx, &page, request, format!("Compte « {username} » enregistré."), "").await
}

/// Les droits : le formulaire dit toutes les regles du compte. Les champs desactives (ce que l'acteur ne detient pas) gardent l'etat precedent.
async fn rights(ctx: Ctx, page: Loaded) -> Reply {
    let mut fields: HashMap<&str, Option<&str>> = HashMap::new();
    for (name, value) in ctx.form.fields.iter() {
        // Un champ envoye deux fois ne dit rien de clair : l'etat precedent reste.
        fields.entry(name).and_modify(|v| *v = None).or_insert(Some(value));
    }
    let account = &page.account;
    let rules = form::parse(
        |name| fields.get(name).copied().flatten(),
        account.rules.as_deref().unwrap_or_default(),
        &page.catalog,
        &page.stations,
    );
    let request = UserUpsertRequest {
        is_super_admin: if ctx.rights.is_super_admin {
            Some(ctx.input().flag("SuperInput"))
        } else {
            account.is_super_admin
        },
        rules: Some(rules),
        ..page.unchanged()
    };
    let message = format!(
        "Droits de « {} » enregistrés : ils s'appliquent à ses sessions ouvertes en moins d'une minute.",
        account.username
    );
    apply(&ctx, &page, request, message, "").await
}

/// Copie les regles d'un autre compte, sans son drapeau : la garde vaut comme pour une saisie.
async fn copy(ctx: Ctx, page: Loaded) -> Reply {
    let asked = ctx.input().text("CopyFrom").unwrap_or_default();
    let source = page
        .others
        .iter()
        .find(|a| a.is_super_admin != Some(true) && text::eq_ignore_case(&a.username, asked));
    let Some(source) = source else {
        return fail(&ctx, "Choisissez le compte à copier.", &page.back).await;
    };
    let request = UserUpsertRequest {
        rules: Some(source.rules.clone().unwrap_or_default()),
        ..page.unchanged()
    };
    let message = format!("Droits de « {} » copiés sur « {} ».", source.username, page.account.username);
    let note = format!(" ; copie de {}", source.username);
    apply(&ctx, &page, request, message, &note).await
}

async fn apply(ctx: &Ctx, page: &Loaded, request: UserUpsertRequest, message: String, note: &str) -> Reply {
    match ctx.users.change(&request, Some(ctx.user()?.user_name())).await {
        Ok(change) => {
            audit(ctx, "user.upsert", None, &(change.summary + note)).await;
            done(ctx, message, &page.back).await
        }
        Err(failure) => {
            let refusal = refusal(failure)?;
            let details = format!("{} : {refusal}", user_audit_text(&request));
            refused(ctx, "user.upsert", None, &details).await;
            fail(ctx, refusal, &page.back).await
        }
    }
}

async fn password(ctx: Ctx, page: Loaded) -> Reply {
    let input = ctx.input();
    let password = input.text("ResetPassword");
    if password != input.text("ResetConfirm") {
        return fail(&ctx, "Les deux saisies du mot de passe diffèrent.", &page.back).await;
    }
    let Some(password) = password else {
        return fail(&ctx, "Saisissez le nouveau mot de passe.", &page.back).await;
    };
    if text::len(password) > UserService::MAX_PASSWORD_LENGTH {
        let refusal = format!("Mot de passe de {} caractères au plus.", UserService::MAX_PASSWORD_LENGTH);
        return fail(&ctx, refusal, &page.back).await;
    }
    let request = UserUpsertRequest {
        password: Some(password.to_owned()),
        ..page.unchanged()
    };
    let username = &page.account.username;
    match ctx.users.change(&request, Some(ctx.user()?.user_name())).await {
        Ok(change) => {
            audit(&ctx, "user.upsert", None, &(change.summary + " (réinitialisation)")).await;
            // Son propre mot de passe : la session courante est reemise avec la nouvelle empreinte.
            if page.is_self
                && let Some(row) = ctx.users.get(ctx.user()?.user_id()).await?
            {
                ctx.admin.sign_in(&ctx, &row).await?;
            }
            let message = format!(
                "Mot de passe de « {username} » réinitialisé : ses sessions de l'administration web sont fermées. Transmettez-le par un canal sûr."
            );
            done(&ctx, message, &page.back).await
        }
        Err(failure) => {
            let refusal = refusal(failure)?;
            refused(
                &ctx,
                "user.upsert",
                None,
                &format!("{username} : réinitialisation refusée ({refusal})"),
            )
            .await;
            fail(&ctx, refusal, &page.back).await
        }
    }
}

/// Telephone perdu (ADR-0056) : efface le second facteur et les codes de secours ; le compte s'enrolera a sa prochaine connexion par mot de passe. Aucune session
/// n'est coupee : un poste a l'antenne continue. Reinitialiser celui d'un super administrateur reviendrait a le prendre : seul un autre le fait.
async fn reset_totp(ctx: Ctx, page: Loaded) -> Reply {
    if !ctx.input().flag("ConfirmTotpReset") {
        let refusal = "Cochez la case de confirmation pour réinitialiser le téléphone de ce compte.";
        return fail(&ctx, refusal, &page.back).await;
    }
    if page.access.is_super_admin && !ctx.rights.is_super_admin {
        let refusal = "Seul un super administrateur peut réinitialiser le téléphone d'un super administrateur.";
        return fail(&ctx, refusal, &page.back).await;
    }
    let username = &page.account.username;
    let (note, message) = if ctx.users.reset_totp(username).await? {
        (
            "téléphone et codes de secours effacés",
            format!(
                "Téléphone de « {username} » réinitialisé : il reliera une appli à sa prochaine connexion par mot de passe. Ses postes ouverts continuent."
            ),
        )
    } else {
        ("rien à effacer", format!("« {username} » n'avait pas de téléphone relié."))
    };
    audit(&ctx, "totp.reset", None, &format!("{username} : {note} (administration web)")).await;
    done(&ctx, message, &page.back).await
}

async fn delete(ctx: Ctx, page: Loaded) -> Reply {
    if !ctx.input().flag("ConfirmDelete") {
        return fail(&ctx, "Cochez la case de confirmation pour supprimer le compte.", &page.back).await;
    }
    let username = &page.account.username;
    let deleted: Result<bool> = ctx.users.delete(username, Some(ctx.user()?.user_name())).await;
    match deleted {
        Ok(_) => {
            audit(&ctx, "user.delete", None, username).await;
            done(&ctx, format!("Compte « {username} » supprimé."), LIST).await
        }
        Err(failure) => {
            let refusal = refusal(failure)?;
            refused(&ctx, "user.delete", None, &format!("{username} : {refusal}")).await;
            fail(&ctx, refusal, &page.back).await
        }
    }
}
