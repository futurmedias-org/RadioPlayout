//! Comptes : liste et creation. Memes comptes que le poste et que `radio-server user` ([`UserService`] : garde anti-escalade, regle du dernier super
//! administrateur). Mot de passe initial saisi par celui qui cree le compte, jamais genere puis affiche. Un compte neuf n'a aucun droit : ils se reglent sur sa
//! page, ou se copient d'un autre compte (ADR-0059).

use askama::Template;
use axum::http::StatusCode;
use indexmap::IndexSet;
use radio_contracts::{AccountAccess, UserDto, UserRole, UserUpsertRequest, access_summary, perm, text};
use radio_server_core::administration::StationAdminService;

use super::is_refusal;
use crate::admin::frame::{Frame, Head, audit, done, refused, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::admin_operations::user_audit_text;
use crate::http::url::escape;
use crate::http::{Ctx, Reply};
use crate::security::{TotpAccountState, UserService};

pub(super) static PAGE: Page = Page::new(
    "/admin/comptes",
    PageDecision::Need(&[perm::COMPTES_VOIR]),
    &[Handler::GET, Handler::post("create").need(&[perm::COMPTES_CREER])],
);

#[derive(Template)]
#[template(path = "admin/comptes.html")]
struct View {
    p: Frame,
    /// Le serveur demande un code du telephone.
    totp_required: bool,
    accounts: Vec<Account>,
    new_username: String,
    new_display_name: String,
    /// Compte dont copier les droits ; vide sans choix.
    new_copy_from: String,
}

struct Account {
    user: UserDto,
    rights: String,
    stations: String,
    totp: Option<TotpAccountState>,
    is_me: bool,
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    if ctx.handler == "create" {
        return create(ctx).await;
    }
    let accounts = ctx.users.list().await?;
    page(&ctx, accounts, None).await
}

async fn page(ctx: &Ctx, accounts: Vec<UserDto>, error: Option<String>) -> Reply {
    let mut totp = ctx.users.totp_states().await?;
    let stations = StationAdminService::new(&ctx.context.db).list().await?;
    let codes: Vec<String> = stations.into_iter().map(|s| s.code).collect();
    let me = ctx.user()?.user_name();
    let input = ctx.input();
    let text = |name| input.string(name).unwrap_or_default();
    let view = View {
        p: Frame::new(ctx, Head::new("Comptes", "comptes").error(error)).await?,
        totp_required: ctx.totp.required(),
        accounts: accounts
            .into_iter()
            .map(|user| {
                let access = user.access();
                Account {
                    rights: rights_text(&access, &codes),
                    stations: access_summary::stations_text(&access, &codes),
                    totp: totp.remove(&user.id),
                    is_me: text::eq_ignore_case(&user.username, me),
                    user,
                }
            })
            .collect(),
        new_username: text("NewUsername"),
        new_display_name: text("NewDisplayName"),
        new_copy_from: text("NewCopyFrom"),
    };
    show(StatusCode::OK, &view)
}

/// Les categories ou le compte a au moins un droit, en clair : ce qu'on lit d'un coup d'oeil dans la liste.
fn rights_text(rights: &AccountAccess, stations: &[String]) -> String {
    let categories: IndexSet<String> = access_summary::lines(rights, stations, None)
        .into_iter()
        .map(|l| l.category)
        .collect();
    if !categories.is_empty() {
        return categories.into_iter().collect::<Vec<_>>().join(", ");
    }
    if rights.is_enabled { "aucun" } else { "—" }.into()
}

async fn create(ctx: Ctx) -> Reply {
    let accounts = ctx.users.list().await?;
    let input = ctx.input();
    let username = input.text("NewUsername").unwrap_or_default().trim();
    let password = input.text("NewPassword");
    let copy_from = input.text("NewCopyFrom");
    let named = |name: &str| accounts.iter().find(|a| text::eq_ignore_case(&a.username, name));
    let source = copy_from.and_then(named);
    let problem = if named(username).is_some() {
        Some(format!("Le compte « {username} » existe déjà : modifiez-le depuis la liste."))
    } else if password != input.text("NewConfirm") {
        Some("Les deux saisies du mot de passe diffèrent.".to_owned())
    } else if text::len(password.unwrap_or_default()) > UserService::MAX_PASSWORD_LENGTH {
        Some(format!("Mot de passe de {} caractères au plus.", UserService::MAX_PASSWORD_LENGTH))
    } else {
        copy_from
            .filter(|_| source.is_none())
            .map(|name| format!("Compte à copier inconnu : « {name} »."))
    };
    if problem.is_some() {
        return page(&ctx, accounts, problem).await;
    }
    let rules = source.and_then(|a| a.rules.clone()).unwrap_or_default();
    let without_rights = rules.is_empty();
    let request = UserUpsertRequest {
        username: username.to_owned(),
        display_name: input.text("NewDisplayName").map_or(username, str::trim).to_owned(),
        password: password.map(str::to_owned),
        role: UserRole::Observer,
        is_enabled: true,
        is_super_admin: Some(false),
        rules: Some(rules),
        ..Default::default()
    };
    match ctx.users.change(&request, Some(ctx.user()?.user_name())).await {
        Ok(change) => {
            let copied = copy_from.map(|name| format!(" ; droits copiés de {name}")).unwrap_or_default();
            audit(&ctx, "user.upsert", None, &(change.summary + &copied)).await;
            let name = &change.user.username;
            let message = format!(
                "Compte « {name} » créé{}. Réglez ses droits ci-dessous, puis transmettez-lui son mot de passe par un canal sûr.",
                if without_rights { ", sans aucun droit" } else { "" }
            );
            done(&ctx, message, &format!("{}/{}", PAGE.template, escape(name))).await
        }
        Err(failure) if is_refusal(&failure) => {
            let details = format!("{} : {failure}", user_audit_text(&request));
            refused(&ctx, "user.upsert", None, &details).await;
            page(&ctx, accounts, Some(failure.to_string())).await
        }
        Err(failure) => Err(failure.into()),
    }
}
