//! Les routes, les pages et leur decision d'acces sont celles du serveur C# : `tests/golden/routes.txt` enumere les siennes (`rust/tools/reference-server-api`).

mod common;

use std::collections::BTreeSet;

use common::{TestDatabase, context, options};
use radio_server_api::admin::PageDecision;
use radio_server_api::admin::page_access::Page;
use radio_server_api::http::routing::ANY;
use radio_server_api::oidc::{OidcClient, OidcOptions};
use radio_server_api::security::RouteDecision;
use radio_server_api::{ApiOptions, ApiServer};

fn page_lines(address: &str, page: &Page, lines: &mut BTreeSet<String>) {
    let of_page = match &page.decision {
        PageDecision::Need(rights) => format!("Need {}", rights.join(" ")),
        PageDecision::SignedIn(_) => "SignedIn".into(),
        PageDecision::Public(_) => "Public".into(),
        PageDecision::Page(_) => unreachable!("une page dans une page"),
    };
    for handler in page.handlers() {
        let verb = if handler.is_post() { "post" } else { "get" };
        let named = if handler.name == verb {
            String::new()
        } else {
            format!(":{}", handler.name)
        };
        let kind = handler
            .need
            .map_or_else(|| of_page.clone(), |rights| format!("Need {}", rights.join(" ")));
        lines.insert(format!("PAGE {address} {verb}{named} {kind}"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_routes_and_their_decisions_are_those_of_the_c_sharp_server() {
    let base = TestDatabase::new().await;
    let client = OidcClient {
        id: "wiki".into(),
        redirect_uri: "https://wiki.example.org/retour".into(),
        secret_file: base.dir.join("absent").display().to_string(),
        legacy_min_role: None,
        label: None,
        url: None,
    };
    let oidc = Some(OidcOptions::new("https://radio.example.org", "radio.example.org", vec![client]));
    let mut context = context(&base.db);
    context.updates_root = Some(base.dir.path().to_owned());
    let api = ApiServer::start(ApiOptions { oidc, ..options() }, context).await.unwrap();
    let mut ours = BTreeSet::new();
    for route in api.routes().iter() {
        let kind = match &route.decision {
            RouteDecision::Public(_) => "Public",
            RouteDecision::SignedIn(_) => "SignedIn",
            RouteDecision::OnStation(_) => "OnStation",
            RouteDecision::OnAnyStation(_) => "OnAnyStation",
            RouteDecision::OnServer(_) => "OnServer",
            RouteDecision::InHandler(..) => "InHandler",
            RouteDecision::OwnCredential(..) => "OwnCredential",
            RouteDecision::Page(PageDecision::Page(page)) => {
                page_lines(route.template, page, &mut ours);
                continue;
            }
            RouteDecision::Page(_) => panic!("{} : page sans gestionnaires", route.template),
        };
        if route.methods.len() == ANY.len() {
            // Le C# ne nomme pas leur droit, verifie par le gestionnaire.
            ours.insert(format!("* {} {kind}", route.template));
            continue;
        }
        let rights = route.decision.permissions().join(" ");
        for method in &route.methods {
            ours.insert(format!("{method} {} {kind} {rights}", route.template).trim_end().to_owned());
        }
    }
    api.stop().await;
    let theirs: BTreeSet<String> = include_str!("golden/routes.txt").lines().map(str::to_owned).collect();
    assert!(theirs.len() > 200);
    let missing: Vec<_> = theirs.difference(&ours).collect();
    let extra: Vec<_> = ours.difference(&theirs).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "absentes : {missing:#?}\nen trop : {extra:#?}"
    );
}
