//! Telechargement du poste (ADR-0055), pour tout compte connecte : un animateur peut venir ici seulement pour installer son poste, sans rien voir de
//! l'administration. La version servie et son installateur pour chaque systeme, les etapes de l'installation et l'adresse a saisir ensuite.

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::perm;
use radio_server_core::updates::PosteFeedStatus;

use super::postes::{channels, system_label};
use crate::admin::frame::{Frame, Head, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::http::url::escape;
use crate::http::{Ctx, Reply};

pub(super) static PAGE: Page = Page::new(
    "/admin/telecharger",
    PageDecision::SignedIn("installer son poste : ouvert à tout compte connecté, ADR-0055"),
    &[Handler::GET],
);

#[derive(Template)]
#[template(path = "admin/telecharger.html")]
struct View {
    p: Frame,
    /// Les systemes qui ont un installateur.
    channels: Vec<(PosteFeedStatus, String)>,
    /// L'adresse par laquelle ce navigateur joint le serveur : c'est celle a saisir dans le poste.
    server_address: String,
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let scheme = if ctx.https { "https" } else { "http" };
    let view = View {
        p: Frame::new(&ctx, Head::new("Télécharger le poste", "telecharger")).await?,
        channels: channels(&ctx)
            .into_iter()
            .filter_map(|c| {
                let file = c.setup_file.clone()?;
                Some((c, file))
            })
            .collect(),
        server_address: format!("{scheme}://{}", ctx.host()),
    };
    show(StatusCode::OK, &view)
}

fn requirements(channel: &str) -> &'static str {
    match channel {
        "win" => "Windows 10 ou 11, 64 bits",
        "osx" => "Mac Apple Silicon (M1 et suivants), macOS 12 ou plus",
        _ => "",
    }
}

fn steps(channel: &str) -> &'static [&'static str] {
    match channel {
        "win" => &[
            "Lancez le programme téléchargé. Aucun droit d'administrateur n'est demandé.",
            "Si Windows affiche « Windows a protégé votre ordinateur », cliquez sur « Informations complémentaires », puis « Exécuter quand même ». Cela n'arrive qu'une fois.",
            "Radio Playout s'ouvre et un raccourci apparaît sur le Bureau.",
        ],
        "osx" => &[
            "Ouvrez le paquet téléchargé et suivez l'installation.",
            "Si macOS refuse de l'ouvrir : Réglages Système, Confidentialité et sécurité, puis « Ouvrir quand même ». Cela n'arrive qu'une fois.",
            "Radio Playout s'ouvre et reste dans le dossier Applications.",
        ],
        _ => &[],
    }
}
