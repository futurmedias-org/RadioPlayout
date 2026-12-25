//! Mediatheque d'une station : categories, racines de scan sous la mediatheque montee (`RADIO_MEDIA_ROOT`), scan en tache de fond avec son etat et l'historique
//! des passages. Memes regles que `radio-server category add`, `root add` et `scan` ([`MediaAdminService`]).

use std::borrow::Borrow;
use std::collections::HashMap;

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::{ItemKind, perm};
use radio_server_core::administration::{CategoryInfo, MediaAdminService, ScanRootInfo, ScanRunInfo, StationInfo};

use super::core_refusal;
use crate::admin::frame::{Frame, Head, audit, done, fail, note, refused, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::scan_jobs::ScanJobStatus;
use crate::admin::ui;
use crate::http::{Ctx, Failure, Reply, empty};

const SOURCES: &[&str] = &[perm::MEDIATHEQUE_SOURCES];
const SORT: &[&str] = &[perm::MEDIATHEQUE_CLASSER];

pub(super) static PAGE: Page = Page::new(
    "/admin/mediatheque",
    PageDecision::Need(&[perm::MEDIATHEQUE_SOURCES, perm::MEDIATHEQUE_CLASSER]),
    &[
        Handler::GET,
        Handler::post("createcategory").need(SORT),
        Handler::post("updatecategory").need(SORT),
        Handler::post("deletecategory").need(SORT),
        Handler::post("addroot").need(SOURCES),
        Handler::post("toggleroot").need(SOURCES),
        Handler::post("removeroot").need(SOURCES),
        Handler::post("scan").need(SOURCES),
        Handler::post("cancelscan").need(SOURCES),
    ],
)
.of_station();

#[derive(Template)]
#[template(path = "admin/mediatheque.html")]
struct View {
    p: Frame,
    of: Option<OfStation>,
    /// Le suivi d'un scan ne montre que lui, et lui seul se recharge : un rechargement automatique effacerait ce qui est en train d'etre saisi.
    following: bool,
    can_analyze: bool,
    media_root: Option<String>,
    root_path: Option<String>,
    root_kind: ItemKind,
    root_category: String,
    root_recursive: bool,
    category_code: Option<String>,
    category_name: String,
    category_kind: ItemKind,
    category_color: String,
}

/// Ce que la page montre d'une station.
struct OfStation {
    st: StationInfo,
    here: String,
    can_sources: bool,
    can_sort: bool,
    categories: Vec<CategoryInfo>,
    roots: Vec<ScanRootInfo>,
    runs: Vec<ScanRunInfo>,
    scan: Option<ScanJobStatus>,
    /// Par categorie, ce qui empeche de la supprimer : son bouton est grise avec la raison.
    blockers: HashMap<i32, Vec<String>>,
    edited: Option<CategoryInfo>,
}

impl OfStation {
    async fn read(ctx: &Ctx, st: &StationInfo) -> Result<Self, Failure> {
        let media = MediaAdminService::new(&ctx.context.db);
        let categories = media.categories(st.id).await?;
        let edited = ctx.input().int("categorie");
        let can = |permission| ctx.rights.can(permission, Some(&st.code));
        Ok(Self {
            here: ctx.station.here(ctx),
            can_sources: can(perm::MEDIATHEQUE_SOURCES),
            can_sort: can(perm::MEDIATHEQUE_CLASSER),
            roots: media.roots(st.id).await?,
            runs: media.recent_scans(st.id, 10).await?,
            scan: ctx.scans.status(st.id),
            blockers: media.category_delete_blockers(st.id).await?,
            edited: categories.iter().find(|c| Some(c.id) == edited).cloned(),
            categories,
            st: st.clone(),
        })
    }

    fn blockers_of(&self, category: &i32) -> Option<&Vec<String>> {
        self.blockers.get(category).filter(|b| !b.is_empty())
    }

    fn running(&self) -> bool {
        self.scan.as_ref().is_some_and(|s| s.running())
    }

    fn nothing_to_scan(&self) -> bool {
        self.roots.iter().all(|r| !r.is_enabled)
    }

    fn root_label(&self, id: &Option<i32>) -> String {
        match id {
            None => "—".into(),
            Some(id) => match self.roots.iter().find(|r| r.id == *id) {
                Some(root) => root.path.clone(),
                None => format!("#{id} (retirée)"),
            },
        }
    }
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let Some(st) = ctx.station.current.clone() else {
        return match ctx.handler {
            "get" => render(&ctx, None).await,
            _ => Ok(empty(StatusCode::NOT_FOUND)),
        };
    };
    match ctx.handler {
        "createcategory" => create_category(ctx, st).await,
        "updatecategory" => update_category(ctx, st).await,
        "deletecategory" => delete_category(ctx, st).await,
        "addroot" => add_root(ctx, st).await,
        "toggleroot" => toggle_root(ctx, st).await,
        "removeroot" => remove_root(ctx, st).await,
        "scan" => scan(ctx, st).await,
        "cancelscan" => cancel_scan(ctx, st).await,
        _ => render(&ctx, None).await,
    }
}

async fn render(ctx: &Ctx, error: Option<String>) -> Reply {
    let input = ctx.input();
    let of = match &ctx.station.current {
        Some(st) => Some(OfStation::read(ctx, st).await?),
        None => None,
    };
    let following = input.flag("suivi") && of.as_ref().is_some_and(OfStation::running);
    let head = Head {
        refresh: following.then_some(5),
        ..Head::new("Médiathèque", "mediatheque").error(error)
    };
    let text = |name| input.string(name).unwrap_or_default();
    let view = View {
        p: Frame::new(ctx, head).await?,
        of,
        following,
        can_analyze: ctx.scans.can_analyze(),
        media_root: ctx.context.media_root.as_ref().map(|r| r.display().to_string()),
        root_path: input.string("RootPath"),
        root_kind: kind(ctx, "RootKind"),
        root_category: text("RootCategory"),
        root_recursive: input.optional_flag("RootRecursive").unwrap_or(true),
        category_code: input.string("CategoryCode"),
        category_name: text("CategoryName"),
        category_kind: kind(ctx, "CategoryKind"),
        category_color: text("CategoryColor"),
    };
    show(StatusCode::OK, &view)
}

fn kind(ctx: &Ctx, name: &str) -> ItemKind {
    ctx.input()
        .read(name, |v| ItemKind::parse(v).filter(|k| k.name().is_some()))
        .unwrap_or(ItemKind::Music)
}

fn kind_name(kind: impl Borrow<ItemKind>) -> &'static str {
    kind.borrow().name().unwrap_or_default()
}

async fn create_category(ctx: Ctx, st: StationInfo) -> Reply {
    let input = ctx.input();
    let media = MediaAdminService::new(&ctx.context.db);
    let code = input.text("CategoryCode").unwrap_or_default();
    let (name, color) = (input.text("CategoryName"), input.text("CategoryColor"));
    match media.create_category(st.id, code, name, kind(&ctx, "CategoryKind"), color).await {
        Ok(c) => {
            let details = format!("{} « {} » ({})", c.code, c.name, kind_name(c.kind));
            audit(&ctx, "category.create", Some(st.id), &details).await;
            done(&ctx, format!("Catégorie {} créée.", c.code), &ctx.station.here(&ctx)).await
        }
        Err(failure) => {
            let refusal = core_refusal(failure)?;
            refused(&ctx, "category.create", Some(st.id), &format!("{code} : {refusal}")).await;
            render(&ctx, Some(refusal)).await
        }
    }
}

async fn update_category(ctx: Ctx, st: StationInfo) -> Reply {
    let input = ctx.input();
    let media = MediaAdminService::new(&ctx.context.db);
    let id = input.int("CategoryId").unwrap_or(0);
    let (name, color) = (input.text("CategoryName"), input.text("CategoryColor"));
    let here = ctx.station.here(&ctx);
    match media.update_category(st.id, id, name, kind(&ctx, "CategoryKind"), color).await {
        Ok(c) => {
            let color = c.color.as_ref().map(|c| format!(", {c}")).unwrap_or_default();
            let details = format!("{} « {} » ({}{color})", c.code, c.name, kind_name(c.kind));
            audit(&ctx, "category.update", Some(st.id), &details).await;
            done(&ctx, format!("Catégorie {} enregistrée.", c.code), &here).await
        }
        Err(failure) => {
            let refusal = core_refusal(failure)?;
            refused(&ctx, "category.update", Some(st.id), &format!("#{id} : {refusal}")).await;
            fail(&ctx, refusal, &format!("{here}&categorie={id}")).await
        }
    }
}

/// Seulement une categorie vide et inutilisee : le bouton est grise sinon, et la regle tient aussi ici.
async fn delete_category(ctx: Ctx, st: StationInfo) -> Reply {
    const UNKNOWN: &str = "Catégorie introuvable : actualisez la page.";
    let input = ctx.input();
    let media = MediaAdminService::new(&ctx.context.db);
    let id = input.int("CategoryId").unwrap_or(0);
    let here = ctx.station.here(&ctx);
    let Some(c) = media.categories(st.id).await?.into_iter().find(|c| c.id == id) else {
        return fail(&ctx, UNKNOWN, &here).await;
    };
    let back = format!("{here}&categorie={}", c.id);
    if !input.flag("ConfirmDelete") {
        let refusal = format!("Cochez la case de confirmation pour supprimer la catégorie {}.", c.code);
        return fail(&ctx, refusal, &back).await;
    }
    match media.delete_category(st.id, c.id).await {
        Ok(false) => fail(&ctx, UNKNOWN, &here).await,
        Ok(true) => {
            audit(&ctx, "category.delete", Some(st.id), &format!("{} « {} »", c.code, c.name)).await;
            done(&ctx, format!("Catégorie {} supprimée.", c.code), &here).await
        }
        Err(failure) => {
            let refusal = core_refusal(failure)?;
            refused(&ctx, "category.delete", Some(st.id), &format!("{} : {refusal}", c.code)).await;
            fail(&ctx, refusal, &back).await
        }
    }
}

async fn add_root(ctx: Ctx, st: StationInfo) -> Reply {
    let here = ctx.station.here(&ctx);
    let Some(media_root) = &ctx.context.media_root else {
        let refusal = "RADIO_MEDIA_ROOT n'est pas défini sur ce serveur : ajoutez la racine en ligne de commande (radio-server root add).";
        return fail(&ctx, refusal, &here).await;
    };
    let input = ctx.input();
    let path = input.text("RootPath").unwrap_or_default();
    let recursive = input.optional_flag("RootRecursive").unwrap_or(true);
    let category = input.text("RootCategory");
    let added = MediaAdminService::new(&ctx.context.db)
        .add_root(st.id, path, recursive, kind(&ctx, "RootKind"), category, Some(media_root))
        .await;
    match added {
        Ok(root) => {
            let category = root.default_category_code.map(|c| format!(", {c}")).unwrap_or_default();
            let recursive = if root.recursive { ", récursive" } else { "" };
            let details = format!("{} ({}{category}{recursive})", root.path, kind_name(root.default_kind));
            audit(&ctx, "root.add", Some(st.id), &details).await;
            let message = format!("Racine {} ajoutée : lancez un scan pour l'indexer.", root.path);
            done(&ctx, message, &here).await
        }
        Err(failure) => {
            let refusal = core_refusal(failure)?;
            refused(&ctx, "root.add", Some(st.id), &format!("{path} : {refusal}")).await;
            render(&ctx, Some(refusal)).await
        }
    }
}

const UNKNOWN_ROOT: &str = "Racine introuvable : actualisez la page.";

async fn toggle_root(ctx: Ctx, st: StationInfo) -> Reply {
    let input = ctx.input();
    let media = MediaAdminService::new(&ctx.context.db);
    let (id, enable) = (input.int("RootId").unwrap_or(0), input.flag("Enable"));
    let here = ctx.station.here(&ctx);
    let root = media.roots(st.id).await?.into_iter().find(|r| r.id == id);
    match root {
        Some(root) if media.set_root_enabled(st.id, id, enable).await? => {
            let state = if enable { "activée" } else { "désactivée" };
            audit(&ctx, "root.update", Some(st.id), &format!("{} : {state}", root.path)).await;
            done(&ctx, format!("Racine {} {state}.", root.path), &here).await
        }
        _ => fail(&ctx, UNKNOWN_ROOT, &here).await,
    }
}

async fn remove_root(ctx: Ctx, st: StationInfo) -> Reply {
    let id = ctx.input().int("RootId").unwrap_or(0);
    let here = ctx.station.here(&ctx);
    let Some(removed) = MediaAdminService::new(&ctx.context.db).remove_root(st.id, id).await? else {
        return fail(&ctx, UNKNOWN_ROOT, &here).await;
    };
    audit(&ctx, "root.remove", Some(st.id), &removed.path).await;
    let message = format!(
        "Racine {} retirée de la liste (les éléments déjà indexés restent en médiathèque).",
        removed.path
    );
    done(&ctx, message, &here).await
}

async fn scan(ctx: Ctx, st: StationInfo) -> Reply {
    let started = ctx.scans.start(st.id, &st.code, ctx.user()?.user_name()).await?;
    let here = ctx.station.here(&ctx);
    match started {
        Ok(message) => {
            audit(&ctx, "scan.start", Some(st.id), &message).await;
            done(&ctx, message, &follow(&here)).await
        }
        Err(refusal) => {
            refused(&ctx, "scan.start", Some(st.id), refusal).await;
            fail(&ctx, refusal, &here).await
        }
    }
}

async fn cancel_scan(ctx: Ctx, st: StationInfo) -> Reply {
    let cancelled = ctx.scans.cancel(st.id);
    let details = if cancelled { "arrêt demandé" } else { "aucun scan en cours" };
    note(&ctx, "scan.cancel", Some(st.id), details, cancelled).await;
    let here = ctx.station.here(&ctx);
    if cancelled {
        let message = "Arrêt du scan demandé : la racine en cours s'arrête proprement.";
        done(&ctx, message, &follow(&here)).await
    } else {
        fail(&ctx, "Aucun scan en cours.", &here).await
    }
}

fn follow(here: &str) -> String {
    format!("{here}&suivi=true")
}
