//! Stereo Tool integre (ADR-0041) de la station tenue par ce serveur : etat, activation, bypass, reduction du niveau du traite, licence en ecriture seule, presets
//! .sts et ouverture de l'interface web relayee par l'API. Memes operations que `S/stereotool/…` ([`StereoToolService`]). Les fichiers vivent sur le volume du
//! serveur qui tient la station : une station tenue ailleurs se regle depuis le sien.

use std::sync::Arc;

use askama::Template;
use axum::http::StatusCode;
use axum::http::header::{ACCEPT_RANGES, RANGE};
use radio_contracts::{DateTime, StereoToolStatusDto, StereoToolStsDto, perm, text};
use radio_server_core::CoreError;
use radio_server_core::administration::StationInfo;
use radio_server_core::encoders::{StereoToolService, StereoToolStore, safe_name, stereo_tool_settings};
use url::Url;

use super::core_refusal;
use crate::admin::frame::{Frame, Head, audit, done, fail, refused, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::admin_operations;
use crate::hosting::StationRuntime;
use crate::http::files::{self, FileReply, Source};
use crate::http::url::escape;
use crate::http::{Ctx, Reply, redirect};

const SETTINGS: &[&str] = &[perm::TRAITEMENT_REGLER];
const BYPASS: &[&str] = &[perm::TRAITEMENT_BYPASS];
const LICENCE: &[&str] = &[perm::TRAITEMENT_LICENCE];

pub(super) static PAGE: Page = Page::new(
    "/admin/stereotool",
    PageDecision::Need(&[perm::TRAITEMENT_REGLER, perm::TRAITEMENT_BYPASS, perm::TRAITEMENT_LICENCE]),
    &[
        Handler::GET,
        Handler::get("download").need(SETTINGS),
        Handler::post("enable").need(BYPASS),
        Handler::post("bypass").need(BYPASS),
        Handler::post("reduction").need(SETTINGS),
        Handler::post("licence").need(LICENCE),
        Handler::post("clearlicence").need(LICENCE),
        Handler::post("upload").need(SETTINGS),
        Handler::post("activate").need(SETTINGS),
        Handler::post("openui").need(SETTINGS),
    ],
)
.of_station()
.accepting(Page::UPLOAD_LIMIT);

#[derive(Template)]
#[template(path = "admin/stereo_tool.html")]
struct View {
    p: Frame,
    st: Option<StationInfo>,
    hosted: bool,
    tool: Option<Tool>,
}

struct Tool {
    s: StereoToolStatusDto,
    history: Vec<StereoToolStsDto>,
    /// RADIO_STEREOTOOL_CMD impose le traitement.
    forced: bool,
    output_gain_db: f64,
    /// Interface publiee par l'ingress d'administration, seulement une adresse https.
    external_ui_url: Option<String>,
}

impl Tool {
    fn most_reduction() -> String {
        plain(-stereo_tool_settings::MIN_OUTPUT_GAIN_DB)
    }

    fn reduction(&self) -> String {
        db(-self.output_gain_db)
    }

    fn reduction_value(&self) -> String {
        plain(-self.output_gain_db)
    }
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let Some(st) = ctx.station.current.clone() else {
        return match ctx.handler {
            "get" => render(ctx, None, None).await,
            _ => unavailable(&ctx, None).await,
        };
    };
    let runtime = ctx.context.hosting.get(&st.code);
    if ctx.handler == "get" {
        return render(ctx, Some(st), runtime).await;
    }
    if ctx.handler == "openui" {
        return open_ui(ctx, st, runtime).await;
    }
    let Some(tool) = runtime.as_ref().and_then(|r| r.stereo_tool.clone()) else {
        return unavailable(&ctx, runtime.as_deref()).await;
    };
    match ctx.handler {
        "enable" => enable(ctx, st, tool).await,
        "bypass" => bypass(ctx, st, tool).await,
        "reduction" => reduction(ctx, st, tool).await,
        "licence" => licence(ctx, st, tool).await,
        "clearlicence" => clear_licence(ctx, st, tool).await,
        "upload" => upload(ctx, st, tool).await,
        "activate" => activate(ctx, st, tool).await,
        _ => download(ctx, st, tool).await,
    }
}

async fn render(ctx: Ctx, st: Option<StationInfo>, runtime: Option<Arc<StationRuntime>>) -> Reply {
    let service = runtime.as_ref().and_then(|r| r.stereo_tool.as_ref());
    let external = ctx.context.stereo_tool_ui_url.as_deref().and_then(|u| Url::parse(u).ok());
    let external = external.filter(|u| u.scheme() == "https").map(String::from);
    let view = View {
        p: Frame::new(&ctx, Head::new("Stereo Tool", "stereotool")).await?,
        st,
        hosted: runtime.is_some(),
        tool: service.map(|service| Tool {
            s: service.status(),
            history: service.store().history(),
            forced: service.forced_by_environment(),
            output_gain_db: service.output_gain_db(),
            external_ui_url: external,
        }),
    };
    show(StatusCode::OK, &view)
}

async fn unavailable(ctx: &Ctx, runtime: Option<&StationRuntime>) -> Reply {
    let refusal = match runtime {
        None => "Cette station n'est pas tenue par ce serveur : Stereo Tool se règle sur le serveur qui la tient.",
        Some(_) => "Traitement intégré indisponible : ce serveur tourne sans encodeurs.",
    };
    fail(ctx, refusal, &ctx.station.here(ctx)).await
}

/// « 3,5 dB ».
fn db(db: f64) -> String {
    format!("{} dB", plain(db).replace('.', ","))
}

/// Une decimale au plus : « 3.5 », « 4 ».
fn plain(value: f64) -> String {
    let text = text::fixed(value, 1);
    match text.strip_suffix(".0") {
        Some("-0") => "0".into(),
        Some(whole) => whole.to_owned(),
        None => text,
    }
}

async fn enable(ctx: Ctx, st: StationInfo, tool: Arc<StereoToolService>) -> Reply {
    let on = ctx.input().flag("Value");
    let here = ctx.station.here(&ctx);
    if !on && tool.forced_by_environment() {
        let refusal =
            "RADIO_STEREOTOOL_CMD est posé (chart : stereoTool.enabled) : le traitement reste actif tant que cette variable l'impose.";
        return fail(&ctx, refusal, &here).await;
    }
    tool.set_enabled(on).await?;
    let (details, message) = if on {
        (
            "traitement intégré activé",
            "Traitement intégré activé : Stereo Tool démarre (son brut aligné le temps de calibrer sa latence).",
        )
    } else {
        (
            "traitement intégré désactivé : les sorties prennent le bus, au niveau réglé",
            "Traitement intégré désactivé : les sorties prennent le bus, au niveau réglé.",
        )
    };
    audit(&ctx, "stereotool.enable", Some(st.id), details).await;
    done(&ctx, message, &here).await
}

async fn bypass(ctx: Ctx, st: StationInfo, tool: Arc<StereoToolService>) -> Reply {
    let on = ctx.input().flag("Value");
    tool.set_bypass(on).await?;
    audit(&ctx, "stereotool.bypass", Some(st.id), admin_operations::bypass_audit_text(on)).await;
    let message = if on {
        "Bypass activé : le son brut (aligné) part à l'antenne, Stereo Tool continue de tourner."
    } else {
        "Bypass retiré : retour au son traité."
    };
    done(&ctx, message, &ctx.station.here(&ctx)).await
}

/// Reduction en dB, saisie positive (« 6 » = -6 dB) ; un signe moins est admis.
async fn reduction(ctx: Ctx, st: StationInfo, tool: Arc<StereoToolService>) -> Reply {
    let here = ctx.station.here(&ctx);
    let typed = ctx.input().text("Reduction").unwrap_or_default();
    let typed = typed.trim().replace(',', ".").replace('−', "-");
    let Some(asked) = typed.parse::<f64>().ok().filter(|v| v.is_finite()) else {
        let refusal = format!(
            "Réduction illisible : un nombre de décibels entre 0 et {} est attendu (ex. 3 ou 4,5).",
            db(-stereo_tool_settings::MIN_OUTPUT_GAIN_DB)
        );
        return fail(&ctx, refusal, &here).await;
    };
    let before = tool.output_gain_db();
    let kept = tool.set_output_gain(-asked.abs()).await?;
    let details = format!("réduction du traité : {} (avant {})", db(-kept), db(-before));
    audit(&ctx, "stereotool.level", Some(st.id), &details).await;
    let message = if kept == 0.0 {
        "Aucune réduction : les sorties « traité » partent à plein niveau.".to_owned()
    } else {
        format!(
            "Sorties « traité » réduites de {}, tout de suite et en fondu court, brut de remplacement compris (démarrage, panne, bypass). Les sorties « brut » ne \
             changent pas.",
            db(-kept)
        )
    };
    done(&ctx, message, &here).await
}

async fn licence(ctx: Ctx, st: StationInfo, tool: Arc<StereoToolService>) -> Reply {
    let here = ctx.station.here(&ctx);
    let key = ctx.input().text("LicenceKey").unwrap_or_default();
    if let Some(invalid) = StereoToolStore::licence_error(Some(key)) {
        refused(&ctx, "stereotool.licence", Some(st.id), "clé refusée (forme)").await;
        return fail(&ctx, format!("Clé refusée : {invalid}"), &here).await;
    }
    tool.set_licence(key).await?;
    // La cle n'apparait jamais : ni dans la page, ni dans l'audit, ni dans le journal (seulement sa fin).
    audit(&ctx, "stereotool.licence", Some(st.id), &admin_operations::licence_audit_text(key)).await;
    done(&ctx, "Licence enregistrée : Stereo Tool redémarre avec elle, sans couture.", &here).await
}

async fn clear_licence(ctx: Ctx, st: StationInfo, tool: Arc<StereoToolService>) -> Reply {
    let (details, message) = if tool.clear_licence().await? {
        ("licence retirée", "Licence retirée : Stereo Tool ajoutera son annonce.")
    } else {
        ("aucune licence à retirer", "Aucune licence à retirer.")
    };
    audit(&ctx, "stereotool.licence", Some(st.id), details).await;
    done(&ctx, message, &ctx.station.here(&ctx)).await
}

async fn upload(ctx: Ctx, st: StationInfo, tool: Arc<StereoToolService>) -> Reply {
    let here = ctx.station.here(&ctx);
    let Some(file) = ctx.input().file("StsFile").filter(|f| !f.content.is_empty()) else {
        return fail(&ctx, "Choisissez un fichier .sts à envoyer.", &here).await;
    };
    let name = safe_name(Some(&file.file_name));
    let user = ctx.user()?.user_name();
    let length = i64::try_from(file.content.len()).ok();
    match tool.upload_sts(&file.content[..], &name, length, Some(user)).await {
        Ok(result) => {
            audit(
                &ctx,
                "stereotool.sts.upload",
                Some(st.id),
                &admin_operations::sts_audit_text(&result),
            )
            .await;
            let warnings = match result.warnings.is_empty() {
                true => String::new(),
                false => format!(" Avertissements : {}", result.warnings.join(" ; ")),
            };
            done(&ctx, format!("{}{warnings}", result.message), &here).await
        }
        Err(failure) => {
            let refusal = core_refusal(failure)?;
            refused(&ctx, "stereotool.sts.upload", Some(st.id), &format!("{name} : {refusal}")).await;
            fail(&ctx, format!("Preset refusé : {refusal}"), &here).await
        }
    }
}

async fn activate(ctx: Ctx, st: StationInfo, tool: Arc<StereoToolService>) -> Reply {
    let here = ctx.station.here(&ctx);
    let name = ctx.input().text("StsName").unwrap_or_default();
    match tool.activate_sts(name).await {
        Ok(sts) => {
            audit(&ctx, "stereotool.sts.activate", Some(st.id), name).await;
            let message = format!("Preset « {} » réactivé : Stereo Tool redémarre avec lui.", sts.name);
            done(&ctx, message, &here).await
        }
        Err(failure) => {
            let refusal = match failure {
                CoreError::NotFound(refusal) => refusal,
                failure => core_refusal(failure)?,
            };
            refused(&ctx, "stereotool.sts.activate", Some(st.id), &format!("{name} : {refusal}")).await;
            fail(&ctx, refusal, &here).await
        }
    }
}

async fn download(mut ctx: Ctx, st: StationInfo, tool: Arc<StereoToolService>) -> Reply {
    let store = tool.store();
    let path = store.active_file_path();
    let written = path.as_ref().and_then(|p| p.metadata().ok());
    let (Some(sts), Some(path), Some(written)) = (store.active(), path, written) else {
        return fail(&ctx, "Aucun preset actif à télécharger.", &ctx.station.here(&ctx)).await;
    };
    let details = format!("{} ({} octets)", sts.name, sts.size_bytes);
    audit(&ctx, "stereotool.sts.download", Some(st.id), &details).await;
    // Un petit fichier, toujours envoye en entier.
    ctx.parts.headers.remove(RANGE);
    let file = FileReply {
        source: Source::Disk(path),
        length: written.len(),
        content_type: "application/octet-stream",
        download_name: Some(&sts.name),
        last_modified: written
            .modified()
            .ok()
            .map(|at| DateTime::from(chrono::DateTime::<chrono::Utc>::from(at))),
        etag: None,
    };
    let mut response = files::serve(&ctx, file, false).await?;
    response.headers_mut().remove(ACCEPT_RANGES);
    Ok(response)
}

/// Interface web de Stereo Tool : ticket a usage unique (60 s) du mandataire de l'API, ouvert dans un nouvel onglet.
async fn open_ui(ctx: Ctx, st: StationInfo, runtime: Option<Arc<StationRuntime>>) -> Reply {
    let known = runtime
        .as_ref()
        .is_some_and(|r| r.stereo_tool.is_some() || r.stereo_tool_ui_port.is_some());
    if !known {
        return unavailable(&ctx, runtime.as_deref()).await;
    }
    let user = ctx.user()?;
    let ticket = ctx.stereo_tool_ui.issue_ticket(user.user_name(), &st.code, user.user_id());
    Ok(redirect(&ticket.url))
}
