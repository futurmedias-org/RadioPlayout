//! Stockage S3 des piges (ADR-0057) : le bucket couvre toutes les stations. La cle secrete est en ecriture seule, comme un mot de passe : jamais renvoyee dans la
//! page, champ vide = inchangee ; le texte saisi n'est jamais reaffiche ni recopie dans un message, un journal ou l'audit. Pris a chaud : le processus qui tient
//! l'antenne relit les reglages, tout de suite s'il est celui-ci, sous 30 s sinon.

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::perm;
use radio_server_core::airchecks::{
    AircheckArchiveStatus, AircheckS3Input, AircheckS3Loaded, AircheckS3Settings, AircheckS3SettingsStore, AircheckS3TestResult,
    S3ObjectStore, known_hours,
};

use super::core_refusal;
use crate::admin::frame::{Frame, Head, audit, done, fail, note, refused, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::http::{Ctx, Reply};

pub(super) static PAGE: Page = Page::new(
    "/admin/piges/s3",
    PageDecision::Need(&[perm::SERVEUR_STOCKAGE]),
    &[Handler::GET, Handler::post("save"), Handler::post("test"), Handler::post("remove")],
);

#[derive(Template)]
#[template(path = "admin/piges_s3.html")]
struct View {
    p: Frame,
    i: Typed,
    /// Des reglages sont enregistres ; et l'envoi, actif ou non.
    stored: Option<bool>,
    has_secret: bool,
    secret_problem: Option<String>,
    secrets_problem: Option<String>,
    /// Ce processus envoie les piges.
    sends: bool,
    statuses: Vec<AircheckArchiveStatus>,
    test_result: Option<AircheckS3TestResult>,
    /// Heures encore connues en base, et leur taille : ce qui devient inaccessible quand les reglages sont retires.
    known_hours: i32,
    known_bytes: i64,
}

/// Les champs, sans la cle secrete : elle n'a aucun chemin vers la page.
struct Typed {
    enabled: bool,
    endpoint: String,
    region: String,
    bucket: String,
    prefix: String,
    access_key: String,
    path_style: bool,
    local_keep_hours: i32,
    max_upload_mbps: i32,
}

impl Typed {
    fn saved(s: &AircheckS3Settings) -> Self {
        Self {
            enabled: s.enabled,
            endpoint: s.endpoint.clone(),
            region: s.region.clone(),
            bucket: s.bucket.clone(),
            prefix: s.prefix.clone(),
            access_key: s.access_key.clone(),
            path_style: s.path_style,
            local_keep_hours: s.local_keep_hours,
            max_upload_mbps: s.max_upload_mbps,
        }
    }

    fn read(input: &AircheckS3Input) -> Self {
        let text = |value: &Option<String>| value.clone().unwrap_or_default();
        Self {
            enabled: input.enabled,
            endpoint: text(&input.endpoint),
            region: text(&input.region),
            bucket: text(&input.bucket),
            prefix: text(&input.prefix),
            access_key: text(&input.access_key),
            path_style: input.path_style,
            local_keep_hours: input.local_keep_hours,
            max_upload_mbps: input.max_upload_mbps,
        }
    }
}

fn typed(ctx: &Ctx) -> AircheckS3Input {
    let input = ctx.input_of("Input.");
    AircheckS3Input {
        enabled: input.flag("Enabled"),
        endpoint: input.string("Endpoint"),
        region: input.string("Region"),
        bucket: input.string("Bucket"),
        prefix: input.string("Prefix"),
        access_key: input.string("AccessKey"),
        secret_key: input.string("SecretKey"),
        path_style: input.flag("PathStyle"),
        local_keep_hours: input.int("LocalKeepHours").unwrap_or(AircheckS3Settings::DEFAULT_LOCAL_KEEP_HOURS),
        max_upload_mbps: input.int("MaxUploadMbps").unwrap_or(AircheckS3Settings::DEFAULT_MAX_UPLOAD_MBPS),
    }
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let store = AircheckS3SettingsStore::new(&ctx.context.db, ctx.context.secrets.clone());
    match ctx.handler {
        "save" => save(ctx, store).await,
        "test" => test(ctx, store).await,
        "remove" => remove(ctx, store).await,
        _ => {
            let stored = store.load().await?;
            let typed = Typed::saved(&stored.settings.clone().unwrap_or_default());
            render(&ctx, &store, stored, typed, None, None).await
        }
    }
}

async fn render(
    ctx: &Ctx,
    store: &AircheckS3SettingsStore,
    stored: AircheckS3Loaded,
    typed: Typed,
    error: Option<String>,
    test_result: Option<AircheckS3TestResult>,
) -> Reply {
    let archive = &ctx.context.aircheck_archive;
    let (known_hours, known_bytes) = known_hours(&ctx.context.db).await?;
    let view = View {
        p: Frame::new(ctx, Head::new("Stockage S3 des piges", "piges-s3").error(error)).await?,
        i: typed,
        has_secret: stored.has_stored_secret(),
        stored: stored.settings.map(|s| s.enabled),
        secret_problem: stored.secret_problem,
        secrets_problem: store.secrets_problem().map(str::to_owned),
        sends: archive.is_some(),
        statuses: archive.as_ref().map(|a| a.statuses()).unwrap_or_default(),
        test_result,
        known_hours,
        known_bytes,
    };
    show(StatusCode::OK, &view)
}

async fn save(ctx: Ctx, store: AircheckS3SettingsStore) -> Reply {
    let input = typed(&ctx);
    match store.save(&input).await {
        Ok((settings, details)) => {
            audit(&ctx, "airchecks.s3.save", None, &details).await;
            let applied = match &ctx.context.aircheck_archive {
                Some(archive) => {
                    archive.refresh();
                    ""
                }
                None => " Le serveur qui tient l'antenne le prend en compte sous 30 s.",
            };
            let message = if settings.enabled {
                "Stockage S3 activé : les piges en attente partent en tâche de fond, sans redémarrage."
            } else {
                "Réglages enregistrés. L'envoi est désactivé : rien n'est effacé, ni ici ni dans le bucket."
            };
            done(&ctx, format!("{message}{applied}"), PAGE.template).await
        }
        Err(failure) => {
            let refusal = core_refusal(failure)?;
            refused(&ctx, "airchecks.s3.save", None, &refusal).await;
            let stored = store.load().await?;
            render(&ctx, &store, stored, Typed::read(&input), Some(refusal), None).await
        }
    }
}

/// Essaie la saisie telle qu'elle est (cle secrete vide : celle enregistree), sans rien enregistrer.
async fn test(ctx: Ctx, store: AircheckS3SettingsStore) -> Reply {
    let input = typed(&ctx);
    let shown = Typed::read(&input);
    let stored = store.load().await?;
    let settings = match store.resolve(&input, &stored) {
        Ok(settings) => settings,
        Err(failure) => {
            let refusal = core_refusal(failure)?;
            return render(&ctx, &store, stored, shown, Some(refusal), None).await;
        }
    };
    if settings.secret_key.is_empty() {
        let missing = || "Saisissez la clé secrète pour essayer.".to_owned();
        let refusal = stored.secret_problem.clone().unwrap_or_else(missing);
        return render(&ctx, &store, stored, shown, Some(refusal), None).await;
    }
    let result = S3ObjectStore::test(&settings, None).await;
    let details = format!("{} : {}", settings.bucket, result.summary());
    note(&ctx, "airchecks.s3.test", None, &details, result.success).await;
    render(&ctx, &store, stored, shown, None, Some(result)).await
}

/// Retire les reglages et la cle secrete. Rien n'est efface, ni du bucket ni du disque.
async fn remove(ctx: Ctx, store: AircheckS3SettingsStore) -> Reply {
    if !ctx.input().flag("ConfirmRemove") {
        let refusal = "Cochez la case de confirmation pour retirer la configuration.";
        return fail(&ctx, refusal, PAGE.template).await;
    }
    let removed = store.remove().await?;
    let details = if removed {
        "configuration retirée, rien n'est effacé du bucket"
    } else {
        "aucune configuration"
    };
    note(&ctx, "airchecks.s3.remove", None, details, removed).await;
    if let Some(archive) = &ctx.context.aircheck_archive {
        archive.refresh();
    }
    done(&ctx, "Configuration retirée : rien n'est effacé du bucket.", PAGE.template).await
}
