//! Une sortie de diffusion : creation, modification, test de connexion, suppression. Memes operations que `PUT / DELETE S/outputs` et `POST S/outputs/test`. Le mot
//! de passe est en ecriture seule : jamais renvoye dans la page, champ vide = inchange ; le texte saisi n'est jamais reaffiche, meme apres une erreur ou un test.

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::{
    BroadcastOutputDto, BroadcastOutputUpsertDto, EncoderProfileDto, EncoderSignalSource, MetadataMode, OutputTestOutcome,
    OutputTestResultDto, StreamCodec, StreamServerKind, perm,
};
use radio_server_core::CoreError;
use radio_server_core::administration::StationInfo;
use radio_server_core::encoders::{EncoderProfileService, relay_rules};
use radio_server_core::secours::SecoursReadiness;

use super::core_refusal;
use super::diffusion::{Outputs, fails, reload, runtime, statuses, works};
use crate::admin::frame::{Frame, Head, audit, done, fail, note, refused, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::admin_operations;
use crate::http::url::escape;
use crate::http::{Ctx, Failure, Reply, empty};

pub(super) static PAGE: Page = Page::new(
    "/admin/diffusion/sortie",
    PageDecision::Need(&[perm::DIFFUSION_SORTIES]),
    &[
        Handler::GET,
        Handler::post("save"),
        Handler::post("disable"),
        Handler::post("test"),
        Handler::post("delete"),
    ],
)
.of_station();

/// Ce que coute de perdre cette sortie, ecrit sur la page.
const SECOURS_CONSEQUENCE: &str =
    "la station n'a plus de secours : si le serveur s'arrête, rien ne prend le relais et les auditeurs n'entendent plus rien";

const BITRATES: [i32; 10] = [32, 48, 64, 96, 112, 128, 160, 192, 256, 320];

#[derive(Template)]
#[template(path = "admin/sortie.html")]
struct View {
    p: Frame,
    st: StationInfo,
    id: String,
    i: Typed,
    existing: Option<BroadcastOutputDto>,
    test_result: Option<OutputTestResultDto>,
    secours_problem: Option<String>,
    /// Cette sortie alimente le secours en ce moment : la perdre, c'est le perdre.
    feeds_secours: bool,
    /// Un enregistrement vient d'etre refuse faute du second geste : la case s'affiche a cote des boutons.
    needs_secours_confirm: bool,
    disabling_loses_secours: bool,
    deleting_loses_secours: bool,
    /// Sorties relayees depuis le montage de celle-ci (ADR-0051) : sans elle, leur relais n'a plus de source et elles s'arretent aussi.
    relay_consequence: String,
    bitrates: Vec<i32>,
}

impl View {
    fn has_password(&self) -> bool {
        self.existing.as_ref().is_some_and(|o| o.password_set)
    }
}

/// Les champs, sans le mot de passe : il n'a aucun chemin vers la page.
struct Typed {
    name: String,
    is_enabled: bool,
    server_kind: StreamServerKind,
    host: String,
    port: i32,
    mount: String,
    user: String,
    codec: StreamCodec,
    bitrate_kbps: i32,
    sample_rate: i32,
    channels: i32,
    stream_name: Option<String>,
    description: Option<String>,
    genre: Option<String>,
    url: Option<String>,
    is_public: bool,
    metadata_mode: MetadataMode,
    metadata_delay_seconds: i32,
    metadata_mount: Option<String>,
    signal_source: EncoderSignalSource,
    /// Relais du flux de secours : montage local recopie vers cette sortie ; vide : le serveur l'encode.
    relay_from_mount: Option<String>,
}

impl Typed {
    fn read(ctx: &Ctx) -> Self {
        let input = ctx.input_of("Input.");
        // Un champ vide est vide ; un champ absent garde la valeur d'une nouvelle sortie.
        let text = |name, default: &str| match input.raw(name) {
            None => default.to_owned(),
            Some(_) => input.string(name).unwrap_or_default(),
        };
        let number = |name, default| input.int(name).unwrap_or(default);
        macro_rules! choice {
            ($kind:ident, $name:literal, $default:ident) => {
                input
                    .read($name, |v| $kind::parse(v).filter(|k| k.name().is_some()))
                    .unwrap_or($kind::$default)
            };
        }
        Self {
            name: text("Name", ""),
            is_enabled: input.flag("IsEnabled"),
            server_kind: choice!(StreamServerKind, "ServerKind", Icecast2),
            host: text("Host", ""),
            port: number("Port", 8000),
            mount: text("Mount", "/live"),
            user: text("User", "source"),
            codec: choice!(StreamCodec, "Codec", Mp3),
            bitrate_kbps: number("BitrateKbps", 128),
            sample_rate: number("SampleRate", 48_000),
            channels: number("Channels", 2),
            stream_name: input.string("StreamName"),
            description: input.string("Description"),
            genre: input.string("Genre"),
            url: input.string("Url"),
            is_public: input.flag("IsPublic"),
            metadata_mode: choice!(MetadataMode, "MetadataMode", Delayed),
            metadata_delay_seconds: number("MetadataDelaySeconds", 8),
            metadata_mount: input.string("MetadataMount"),
            signal_source: choice!(EncoderSignalSource, "SignalSource", Processed),
            relay_from_mount: input.string("RelayFromMount"),
        }
    }

    fn saved(o: &BroadcastOutputDto, relay: Option<&String>) -> Self {
        let o = o.clone();
        Self {
            name: o.name,
            is_enabled: o.is_enabled,
            server_kind: o.server_kind,
            host: o.host,
            port: o.port,
            mount: o.mount,
            user: o.user,
            codec: o.codec,
            bitrate_kbps: o.bitrate_kbps,
            sample_rate: o.sample_rate,
            channels: o.channels,
            stream_name: o.stream_name,
            description: o.description,
            genre: o.genre,
            url: o.url,
            is_public: o.is_public,
            metadata_mode: o.metadata_mode,
            metadata_delay_seconds: o.metadata_delay_seconds,
            metadata_mount: o.metadata_mount,
            signal_source: o.signal_source,
            relay_from_mount: relay.cloned(),
        }
    }

    fn to_dto(&self, id: i64, password: Option<String>) -> BroadcastOutputUpsertDto {
        BroadcastOutputUpsertDto {
            id,
            name: self.name.trim().to_owned(),
            is_enabled: self.is_enabled,
            server_kind: self.server_kind,
            host: self.host.trim().to_owned(),
            port: self.port,
            mount: self.mount.clone(),
            user: self.user.clone(),
            password,
            codec: self.codec,
            bitrate_kbps: self.bitrate_kbps,
            sample_rate: self.sample_rate,
            channels: self.channels,
            stream_name: self.stream_name.clone(),
            description: self.description.clone(),
            genre: self.genre.clone(),
            url: self.url.clone(),
            is_public: self.is_public,
            metadata_mode: self.metadata_mode,
            metadata_delay_seconds: self.metadata_delay_seconds,
            metadata_mount: self.metadata_mount.clone(),
            signal_source: self.signal_source,
        }
    }

    fn is_icecast(&self) -> bool {
        self.server_kind == StreamServerKind::Icecast2
    }

    fn has_codec(&self, name: &str) -> bool {
        self.codec.name() == Some(name)
    }

    fn sends_titles(&self, name: &str) -> bool {
        self.metadata_mode.name() == Some(name)
    }

    fn is_dry(&self) -> bool {
        self.signal_source == EncoderSignalSource::Dry
    }
}

/// La sortie de la page, et les autres de la station.
struct Loaded {
    st: StationInfo,
    id: i64,
    existing: Option<BroadcastOutputDto>,
    outputs: Outputs,
    secours: Option<SecoursReadiness>,
}

#[derive(Default)]
struct Outcome {
    error: Option<String>,
    test_result: Option<OutputTestResultDto>,
    needs_secours_confirm: bool,
}

impl Loaded {
    async fn read(ctx: &Ctx) -> Result<Self, Failure> {
        let not_found = || Failure::from(empty(StatusCode::NOT_FOUND));
        let st = ctx.station.current.clone().ok_or_else(not_found)?;
        let id = ctx.input().long("Id").unwrap_or(0);
        let outputs = Outputs::read(ctx, &st).await?;
        let existing = match id {
            1.. => {
                let p = outputs.profiles.iter().find(|p| p.id == id).ok_or_else(not_found)?;
                let status = statuses(ctx, &st).into_iter().find(|s| s.name == p.name);
                Some(EncoderProfileService::to_output(p, status))
            }
            _ => None,
        };
        Ok(Self {
            secours: outputs.secours(ctx, &st, |p| Some(p.clone())),
            st,
            id,
            existing,
            outputs,
        })
    }

    fn list(&self) -> String {
        format!("/admin/diffusion?station={}", escape(&self.st.code))
    }

    fn form(&self, id: i64) -> String {
        format!("{}?station={}&id={id}", PAGE.template, escape(&self.st.code))
    }

    /// Le secours a une source aujourd'hui et n'en aurait plus avec cette version de la sortie, ou sans elle.
    fn loses_secours(&self, ctx: &Ctx, change: impl Fn(&EncoderProfileDto) -> Option<EncoderProfileDto>) -> bool {
        self.existing.is_some()
            && works(&self.secours)
            && fails(
                &self
                    .outputs
                    .secours(ctx, &self.st, |p| if p.id == self.id { change(p) } else { Some(p.clone()) }),
            )
    }

    fn deleting_loses_secours(&self, ctx: &Ctx) -> bool {
        self.loses_secours(ctx, |_| None)
    }

    fn relay_consequence(&self) -> String {
        let mount = self.existing.as_ref().and_then(|e| relay_rules::normalize(Some(&e.mount)));
        let Some(mount) = mount else {
            return String::new();
        };
        let relayed = |p: &&EncoderProfileDto| {
            let from = self.outputs.relays.get(&p.id);
            p.id != self.id && from.and_then(|from| relay_rules::normalize(Some(from))).as_ref() == Some(&mount)
        };
        let names: Vec<_> = self
            .outputs
            .profiles
            .iter()
            .filter(relayed)
            .map(|p| format!("« {} »", p.name))
            .collect();
        match names.as_slice() {
            [] => String::new(),
            [name] => format!(" La sortie {name}, relayée depuis ce montage, n'aura plus de source et s'arrêtera aussi."),
            names => format!(
                " Les sorties {}, relayées depuis ce montage, n'auront plus de source et s'arrêteront aussi.",
                names.join(", ")
            ),
        }
    }
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let page = Loaded::read(&ctx).await?;
    match ctx.handler {
        "save" => save(ctx, page).await,
        "disable" => disable(ctx, page).await,
        "test" => test(ctx, page).await,
        "delete" => delete(ctx, page).await,
        _ => {
            let typed = match &page.existing {
                Some(o) => Typed::saved(o, page.outputs.relays.get(&o.id)),
                None => Typed {
                    is_enabled: true,
                    stream_name: Some(page.st.name.clone()),
                    ..Typed::read(&ctx)
                },
            };
            render(&ctx, page, typed, Outcome::default()).await
        }
    }
}

async fn render(ctx: &Ctx, page: Loaded, typed: Typed, outcome: Outcome) -> Reply {
    let title = match &page.existing {
        None => "Nouvelle sortie".to_owned(),
        Some(o) => format!("Sortie « {} »", o.name),
    };
    let head = Head {
        back: Some((page.list(), format!("Sorties de {}", page.st.name).into())),
        // Une sortie appartient a sa station : une touche du pont ouvre la liste des sorties de l'autre station.
        switch_path: Some("/admin/diffusion"),
        ..Head::new(title, "diffusion").error(outcome.error)
    };
    let mut bitrates = BITRATES.to_vec();
    if !bitrates.contains(&typed.bitrate_kbps) {
        bitrates.push(typed.bitrate_kbps);
        bitrates.sort_unstable();
    }
    let view = View {
        p: Frame::new(ctx, head).await?,
        id: page.id.to_string(),
        i: typed,
        test_result: outcome.test_result,
        needs_secours_confirm: outcome.needs_secours_confirm,
        feeds_secours: page.existing.is_some() && page.secours.as_ref().is_some_and(|s| s.feeds(page.id)),
        disabling_loses_secours: page.existing.as_ref().is_some_and(|o| o.is_enabled)
            && page.outputs.disabling_loses_secours(ctx, &page.st, page.id),
        deleting_loses_secours: page.deleting_loses_secours(ctx),
        relay_consequence: page.relay_consequence(),
        secours_problem: page.secours.and_then(|s| s.problem),
        bitrates,
        existing: page.existing,
        st: page.st,
    };
    show(StatusCode::OK, &view)
}

fn password(ctx: &Ctx) -> Option<String> {
    ctx.input_of("Input.").string("Password")
}

async fn save(ctx: Ctx, mut page: Loaded) -> Reply {
    let typed = Typed::read(&ctx);
    let dto = typed.to_dto(page.id, password(&ctx));
    let relay = relay_rules::normalize(typed.relay_from_mount.as_deref());
    let changed = |p: &EncoderProfileDto| {
        Some(EncoderProfileDto {
            is_enabled: dto.is_enabled,
            server_kind: dto.server_kind,
            host: dto.host.clone(),
            port: dto.port,
            mount: dto.mount.clone(),
            codec: dto.codec,
            ..p.clone()
        })
    };
    let before = page.outputs.relays.clone();
    match &relay {
        Some(relay) => page.outputs.relays.insert(page.id, relay.clone()),
        None => page.outputs.relays.remove(&page.id),
    };
    let loses_secours = page.loses_secours(&ctx, changed);
    page.outputs.relays = before;
    if loses_secours && !ctx.input().flag("ConfirmSecours") {
        let refusal = "Rien n'est enregistré : ainsi modifiée, cette sortie n'alimenterait plus le flux de secours. Cochez la case à côté du bouton Enregistrer si c'est voulu.";
        let outcome = Outcome {
            error: Some(refusal.into()),
            needs_secours_confirm: true,
            test_result: None,
        };
        return render(&ctx, page, typed, outcome).await;
    }
    let created = page.existing.is_none();
    let details = admin_operations::output_audit_text(&dto, created);
    let saved = match write(&page, &dto, relay.as_deref()).await {
        Ok(saved) => saved,
        Err(failure) => {
            let refusal = core_refusal(failure)?;
            refused(&ctx, "output.save", Some(page.st.id), &format!("{details} : {refusal}")).await;
            let outcome = Outcome {
                error: Some(refusal),
                ..Outcome::default()
            };
            return render(&ctx, page, typed, outcome).await;
        }
    };
    let relayed = relay.as_ref().map(|r| format!(" · relais depuis {r}")).unwrap_or_default();
    let lost = if loses_secours {
        " · flux de secours sans source (confirmé)"
    } else {
        ""
    };
    audit(&ctx, "output.save", Some(page.st.id), &format!("{details}{relayed}{lost}")).await;
    reload(&ctx, &page.st).await?;
    let applied = if relay.is_some() {
        " Le serveur ne l'encode plus : le flux de secours la relaie (il doit tourner, sinon elle ne diffuse rien)."
    } else if runtime(&ctx, &page.st).is_none() {
        " Le serveur de la station la prend en compte sous 60 s."
    } else if saved.is_enabled {
        " Elle redémarre seule, l'antenne n'est pas touchée."
    } else {
        ""
    };
    let message = format!("Sortie « {} » enregistrée.{applied}", saved.name);
    done(&ctx, message, &page.form(saved.id)).await
}

/// Relais retire d'abord : le changement de format qui l'accompagne ne doit pas etre refuse a cause de lui. Pose ensuite : il se verifie sur la sortie enregistree.
async fn write(page: &Loaded, dto: &BroadcastOutputUpsertDto, relay: Option<&str>) -> Result<EncoderProfileDto, CoreError> {
    let service = &page.outputs.service;
    if let (None, Some(existing)) = (relay, &page.existing) {
        service.set_relay(page.st.id, &existing.name, None).await?;
    }
    let saved = service.save_output(page.st.id, dto).await?;
    if relay.is_some() {
        service.set_relay(page.st.id, &saved.name, relay).await?;
    }
    Ok(saved)
}

/// Le second geste : desactiver la source du flux de secours, la case cochee. Rien d'autre ne change.
async fn disable(ctx: Ctx, page: Loaded) -> Reply {
    let Some(existing) = &page.existing else {
        return Ok(empty(StatusCode::NOT_FOUND));
    };
    let form = page.form(existing.id);
    if !ctx.input().flag("ConfirmSecours") {
        let refusal = "Cochez la case de confirmation pour désactiver la sortie.";
        return fail(&ctx, refusal, &format!("{form}#desactiver")).await;
    }
    page.outputs.service.set_enabled(page.st.id, &existing.name, false).await?;
    let details = format!("{} : désactivée · flux de secours sans source (confirmé)", existing.name);
    audit(&ctx, "output.save", Some(page.st.id), &details).await;
    reload(&ctx, &page.st).await?;
    let message = format!(
        "Sortie « {} » désactivée : la station n'a plus de flux de secours tant qu'elle n'est pas réactivée.",
        existing.name
    );
    done(&ctx, message, &form).await
}

async fn test(ctx: Ctx, page: Loaded) -> Reply {
    let typed = Typed::read(&ctx);
    let dto = typed.to_dto(page.id, password(&ctx));
    let statuses = statuses(&ctx, &page.st);
    let (result, details) = admin_operations::test_output(&page.outputs.service, page.st.id, &dto, &statuses).await?;
    note(&ctx, "output.test", Some(page.st.id), &details, result.success).await;
    let outcome = Outcome {
        test_result: Some(result),
        ..Outcome::default()
    };
    render(&ctx, page, typed, outcome).await
}

async fn delete(ctx: Ctx, page: Loaded) -> Reply {
    let Some(existing) = &page.existing else {
        return Ok(empty(StatusCode::NOT_FOUND));
    };
    if !ctx.input().flag("ConfirmDelete") {
        let refusal = "Cochez la case de confirmation pour supprimer la sortie.";
        return fail(&ctx, refusal, &page.form(existing.id)).await;
    }
    let lost = page.deleting_loses_secours(&ctx);
    let Some(removed) = page.outputs.service.delete_by_id(page.st.id, existing.id).await? else {
        refused(&ctx, "output.delete", Some(page.st.id), &format!("#{} inconnue", existing.id)).await;
        return fail(&ctx, "Sortie introuvable : actualisez la page.", &page.list()).await;
    };
    let secours = if lost { " · flux de secours sans source (confirmé)" } else { "" };
    let details = format!("{} ({}:{}{}){secours}", removed.name, removed.host, removed.port, removed.mount);
    audit(&ctx, "output.delete", Some(page.st.id), &details).await;
    reload(&ctx, &page.st).await?;
    let secours = if lost { " La station n'a plus de flux de secours." } else { "" };
    done(&ctx, format!("Sortie « {} » supprimée.{secours}", removed.name), &page.list()).await
}

fn test_tone(result: &OutputTestResultDto) -> &'static str {
    match result.outcome {
        _ if result.success => "ok",
        OutputTestOutcome::Timeout | OutputTestOutcome::DnsFailure => "warning",
        _ => "error",
    }
}
