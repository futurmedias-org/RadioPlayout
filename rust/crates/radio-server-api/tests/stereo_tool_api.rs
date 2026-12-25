//! Stereo Tool integre et sorties de diffusion par l'API, sur une station reelle : roles, bypass, licence en ecriture seule, presets, mandataire de l'interface web
//! (HTTP et WebSocket), sorties sans mot de passe en lecture et appliquees a chaud. Portage de `Api/StereoToolApiTests.cs`.

mod common;

use std::convert::Infallible;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::FromRequestParts;
use axum::extract::ws::{Message as WsMessage, WebSocketUpgrade};
use axum::http::Request;
use common::station::{Bench, Setup, eventually};
use common::ws::{Message, WsClient};
use common::{Http, audit, port};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use radio_audio::FfmpegDecoderFactory;
use radio_contracts::{StreamCodec, StreamServerKind, perm};
use radio_server_api::http::{Response, empty, html_reply, redirect, with_type};
use radio_server_api::stereo_tool_ui_proxy::{StereoToolUiProxy, rewrite_html, upstream_referer};
use radio_server_core::encoders::{EncoderProfileService, StereoToolService};
use radio_server_data::{AuditRow, ServerSettingsStore};
use radio_server_encoders::diagnostics::MiniIcecastServer;
use radio_server_encoders::processing::SignalRouterOptions;
use serde_json::{Value, json};
use tokio::net::TcpListener;

const PROXY: &str = "/api/stations/RADIO/ui/stereotool/";

async fn setup() -> Setup {
    let mut setup = Setup::new().await;
    setup.station.encoders = true;
    setup.station.encoder_router = SignalRouterOptions {
        first_sound_grace_ms: 100,
        ..Default::default()
    };
    setup.station.encoder_reload_every = Some(Duration::from_secs(3600));
    setup.api.access_sweep = Duration::from_millis(200);
    setup
}

fn tool(bench: &Bench) -> &Arc<StereoToolService> {
    bench.host.runtime().stereo_tool.as_ref().unwrap()
}

async fn log(bench: &Bench, action: &str) -> Vec<(String, bool)> {
    let rows: Vec<AuditRow> = audit(&bench.database.db, action).await;
    rows.into_iter().map(|r| (r.details.unwrap_or_default(), r.success)).collect()
}

fn at(path: &str) -> String {
    format!("/api/stations/RADIO/{path}")
}

async fn upload(http: &Http, name: &str, content: &str) -> common::wire::Answer {
    let name = percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC);
    let target = at(&format!("stereotool/sts?fileName={name}&length={}", content.len()));
    http.send("POST", &target, "application/octet-stream", content).await
}

// ------------------------------------------------------------------ fausse interface web

async fn upstream_page(request: Request<Incoming>, port: u16) -> Response {
    let (mut parts, _) = request.into_parts();
    let header = |name: &str| parts.headers.get(name).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default();
    let script = |text: &'static str| with_type(200.try_into().unwrap(), "application/javascript", text);
    match parts.uri.path() {
        "/" => html_reply(
            200.try_into().unwrap(),
            format!(
                "<!doctype html><html><head><title>Stereo Tool</title><script src=\"/app.js\"></script></head><body><img src=\"/img/logo.png\"><a \
                 href=\"//cdn.example.org/x\">x</a><p>cookie={}</p><p>jeton={}</p></body></html>",
                header("cookie"),
                header("authorization")
            ),
        ),
        "/app.js" => script("var st = 'ok';"),
        // Comme stereo_tool_cmd : un Referer qui n'est pas a sa propre adresse lui fait servir sa page d'accueil a la place du fichier.
        "/st-loader.js" => match header("referer") {
            r if !r.is_empty() && !r.starts_with(&format!("http://127.0.0.1:{port}/")) => {
                html_reply(200.try_into().unwrap(), "<!DOCTYPE html><html><body>accueil</body></html>".into())
            }
            _ => script("var loader = 'ok';"),
        },
        "/moved" => redirect("/app.js"),
        "/cached" => {
            let mut response = html_reply(304.try_into().unwrap(), String::new());
            response.headers_mut().insert("etag", "\"1\"".parse().unwrap());
            response
        }
        "/cookie" => {
            let mut response = script("");
            for cookie in ["theme=clair; Path=/", "autre=1; path=/js", "nu=1; path=/; httponly"] {
                response.headers_mut().append("set-cookie", cookie.parse().unwrap());
            }
            response
        }
        "/adresse%20cod%C3%A9e" => with_type(200.try_into().unwrap(), "text/x-adresse", parts.uri.to_string()),
        "/ws" => match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
            Err(_) => empty(400.try_into().unwrap()),
            Ok(upgrade) => upgrade.on_upgrade(async |mut socket| {
                while let Some(Ok(message)) = socket.recv().await {
                    if let WsMessage::Text(text) = message
                        && socket.send(WsMessage::Text(format!("echo:{text}").into())).await.is_err()
                    {
                        break;
                    }
                }
            }),
        },
        _ => empty(404.try_into().unwrap()),
    }
}

/// Interface web factice de Stereo Tool : une page servie a la racine avec des liens absolus, un script, une redirection, un WebSocket d'echo.
async fn start_upstream() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let service = service_fn(move |request| async move { Ok::<_, Infallible>(upstream_page(request, port).await) });
            let connection = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), service);
            tokio::spawn(connection.with_upgrades());
        }
    });
    port
}

async fn with_ui() -> Bench {
    let port = i32::from(start_upstream().await);
    setup()
        .await
        .start_with(|r| r.stereo_tool_ui_port = Some(Arc::new(move || Some(port))))
        .await
}

/// Un navigateur integre, qui a ouvert l'interface : ni jeton ni en-tete de contrat, un cookie.
async fn browser(bench: &Bench, owner: &Http) -> (Http, String) {
    let ticket = owner.post(&at("stereotool/ui-ticket"), Value::Null).await;
    assert_eq!(ticket.status, 200, "{}", ticket.text());
    let opened = Http::bare(&bench.api).get(&ticket.read("url")).await;
    assert_eq!(opened.status, 302, "{}", opened.text());
    let cookie = format!("radio_st_RADIO={}", opened.read("cookie:radio_st_RADIO"));
    (Http::bare(&bench.api).with("Cookie", &cookie), cookie)
}

// ------------------------------------------------------------------ interface web

#[test]
fn the_referer_is_brought_back_to_the_stereo_tool_address() {
    let prefix = StereoToolUiProxy::prefix("RADIO");
    let site = "https://radio.example.org";
    for (referer, expected) in [
        (format!("{site}/api/stations/RADIO/ui/stereotool/"), Some("http://127.0.0.1:8091/")),
        (format!("{site}/api/stations/RADIO/ui/stereotool"), Some("http://127.0.0.1:8091/")),
        (
            format!("{site}/api/stations/radio/ui/stereotool/js/a.js?x=1"),
            Some("http://127.0.0.1:8091/js/a.js?x=1"),
        ),
        (format!("{site}/admin/stereotool?station=RADIO"), None),
        ("pas une adresse".into(), None),
    ] {
        assert_eq!(upstream_referer(&referer, 8091, &prefix).as_deref(), expected, "{referer}");
    }
}

/// index.html de stereo_tool_cmd 11.05 : prefixe = chemin jusqu'au premier « stereotool » compris, plus « / » ; il doit retomber sur le prefixe du mandataire, sinon
/// ses scripts et son WebSocket partent en 404 et l'interface reste sur « Connection Lost ».
#[test]
fn the_proxy_prefix_is_the_one_the_stereo_tool_page_computes_for_its_files_and_websocket() {
    for code in ["RADIO", "AUTRE"] {
        let page = StereoToolUiProxy::prefix(code);
        let end = page.find("stereotool").unwrap();
        assert_eq!(format!("{}stereotool/", &page[..end]), page);
        assert!(StereoToolUiProxy::is_proxy_path(&format!("{page}js/objectsloader-min.js")));
        assert!(!StereoToolUiProxy::is_proxy_path(&format!(
            "/api/stations/{code}/stereotool/status"
        )));
    }
}

#[test]
fn a_page_is_rewritten_under_the_prefix_once() {
    let page = rewrite_html(
        "<HTML><HEAD lang=fr><link HREF = '/a.css'><a href=\"/api/stations/RADIO/ui/stereotool/b\"></a><a href=\"http://LOCALHOST:8091/c\"></a><a \
         href=\"http://localhost:80/d\"></a><header src='//e'>",
        PROXY,
        8091,
    );
    let (start, rest) = page
        .split_once("<base href=\"/api/stations/RADIO/ui/stereotool/\"><script>")
        .unwrap();
    assert_eq!(start, "<HTML><HEAD lang=fr>");
    let (script, rest) = rest.split_once("</script>").unwrap();
    assert!(script.contains("var P='/api/stations/RADIO/ui/stereotool/'") && script.contains(".replace(/^\\//,'')"));
    assert_eq!(
        rest,
        "<link HREF = '/api/stations/RADIO/ui/stereotool/a.css'><a href=\"/api/stations/RADIO/ui/stereotool/b\"></a><a \
         href=\"/api/stations/RADIO/ui/stereotool/c\"></a><a href=\"http://localhost:80/d\"></a><header src='//e'>"
    );
    assert!(
        rewrite_html("<p>nu</p>", PROXY, 1).starts_with("<base href="),
        "sans <head> : en tete"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ui_ticket_is_exchanged_once_for_a_path_scoped_http_only_cookie_and_the_proxy_relays_http_and_websocket() {
    let bench = with_ui().await;
    let admin = bench.login("admin").await;
    let ticket = admin.post(&at("stereotool/ui-ticket"), Value::Null).await;
    let url = ticket.read("url");
    assert!(url.starts_with(&format!("{PROXY}?ticket=")), "{url}");

    // Le navigateur integre n'envoie ni jeton ni en-tete de contrat.
    let stranger = Http::bare(&bench.api);
    let first = stranger.get(&format!("{url}&page=a%20b")).await;
    assert_eq!(first.status, 302);
    assert_eq!(
        first.header("location"),
        Some("/api/stations/RADIO/ui/stereotool/?page=a%20b"),
        "le ticket disparait de l'adresse"
    );
    assert_eq!(first.header("cache-control"), Some("no-store"));
    let session = first.read("cookie:radio_st_RADIO");
    assert_eq!(
        first.read("header:set-cookie"),
        format!("radio_st_RADIO={session}; path=/api/stations/RADIO/ui/stereotool; samesite=strict; httponly")
    );
    let cookie = format!("theme=clair; radio_st_RADIO={session}; radio_admin=secret");
    let browser = stranger.with("Cookie", &cookie);

    let page = browser.with("Authorization", "Bearer secret").get(PROXY).await;
    assert_eq!(page.status, 200);
    let html = page.text();
    for expected in [
        "<base href=\"/api/stations/RADIO/ui/stereotool/\">",
        "src=\"/api/stations/RADIO/ui/stereotool/app.js\"",
        "src=\"/api/stations/RADIO/ui/stereotool/img/logo.png\"",
        "href=\"//cdn.example.org/x\"",
        "<p>cookie=theme=clair</p><p>jeton=</p>",
    ] {
        assert!(html.contains(expected), "{expected} : {html}");
    }
    assert!(
        !html.contains(&session) && !html.contains("secret"),
        "les cookies du serveur ne partent jamais"
    );
    assert_eq!(browser.get(&format!("{PROXY}app.js")).await.text(), "var st = 'ok';");
    // Script charge par la page : le navigateur envoie le Referer de la page relayee.
    let script = browser.with("Referer", &format!("{}{PROXY}", bench.api.base_address));
    assert_eq!(script.get(&format!("{PROXY}st-loader.js")).await.text(), "var loader = 'ok';");
    let moved = browser.get(&format!("{PROXY}moved")).await;
    assert_eq!(
        (moved.status, moved.header("location")),
        (302, Some("/api/stations/RADIO/ui/stereotool/app.js"))
    );
    let cookies = browser.get(&format!("{PROXY}cookie")).await;
    let cookies: Vec<_> = cookies
        .headers
        .iter()
        .filter(|(n, _)| n == "set-cookie")
        .map(|(_, v)| v.as_str())
        .collect();
    let root = PROXY.trim_end_matches('/');
    assert_eq!(
        cookies,
        [
            format!("theme=clair; path={root}"),
            "autre=1; path=/js".into(),
            format!("nu=1; path={root}; httponly")
        ]
    );
    let coded = browser.get(&format!("{PROXY}adresse%20cod%C3%A9e?q=%C3%A9&r=1")).await;
    assert_eq!(coded.text(), "/adresse%20cod%C3%A9e?q=%C3%A9&r=1");
    let cached = browser.get(&format!("{PROXY}cached")).await;
    assert_eq!((cached.status, cached.body.len()), (304, 0));
    assert_eq!(browser.get(&format!("{PROXY}absent")).await.status, 404);

    // WebSocket : meme cookie, meme chemin.
    let mut ws = WsClient::open(port(&bench.api), &format!("{PROXY}ws"), &[("Cookie", &cookie)])
        .await
        .unwrap_or_else(|a| panic!("{} {}", a.status, a.text()));
    ws.send("ping").await;
    assert_eq!(ws.next().await, Message::Text("echo:ping".into()));
    let long = "x".repeat(60_000);
    ws.send(&long).await;
    assert_eq!(ws.next().await, Message::Text(format!("echo:{long}")));
    ws.close().await;
    assert_eq!(ws.next().await, Message::Close(Some(1000), String::new()));
    let refused = WsClient::open(port(&bench.api), &format!("{PROXY}ws"), &[]).await;
    assert_eq!(refused.err().unwrap().status, 401);

    assert_eq!(stranger.get(&url).await.status, 401, "un ticket ne sert qu'une fois");
    assert_eq!(stranger.get(&format!("{PROXY}app.js")).await.status, 401, "sans cookie, rien");
    let other = admin.post(&at("stereotool/ui-ticket"), Value::Null).await.read("url");
    let elsewhere = stranger.get(&other.replace("/RADIO/", "/AUTRE/")).await;
    assert_eq!((elsewhere.status, elsewhere.body.len()), (404, 0), "un ticket vaut pour sa station");

    let julie = bench.login("julie").await;
    assert_eq!(julie.post(&at("stereotool/ui-ticket"), Value::Null).await.status, 403);
    assert_eq!(
        log(&bench, "stereotool.ui").await,
        [("ouverture de l'interface web de Stereo Tool".into(), true)]
    );
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_open_interface_of_stereo_tool_closes_once_the_right_is_withdrawn() {
    let bench = with_ui().await;
    let admin = bench.login("admin").await;
    let account = |password: Option<&str>, rules: &[&str]| {
        let rules: Vec<_> = rules.iter().map(|p| json!({ "pattern": p, "station": "RADIO" })).collect();
        json!({ "username": "reglage", "displayName": "Réglage", "password": password, "role": 0, "isEnabled": true, "allowedStations": null,
                "isSuperAdmin": false, "rules": rules })
    };
    let first = account(Some("motdepasse7"), &[perm::TRAITEMENT_REGLER, perm::ANTENNE_VOIR]);
    let saved = admin.put("/api/users", first).await;
    assert_eq!(saved.status, 200, "{}", saved.text());
    let owner = bench.login_as("reglage", "motdepasse7").await;
    let (browser, cookie) = browser(&bench, &owner).await;
    let script = format!("{PROXY}app.js");
    assert_eq!(browser.get(&script).await.status, 200);
    let mut ws = WsClient::open(port(&bench.api), &format!("{PROXY}ws"), &[("Cookie", &cookie)])
        .await
        .ok()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    ws.send("encore").await;
    assert_eq!(
        ws.next().await,
        Message::Text("echo:encore".into()),
        "le droit est la, la fenetre reste"
    );

    let (second, _) = self::browser(&bench, &owner).await;
    assert_eq!(admin.put("/api/users", account(None, &[perm::ANTENNE_VOIR])).await.status, 200);
    let refused = second.get(&script).await;
    assert_eq!(refused.status, 403);
    assert!(refused.text().contains("<h1>Acc&#232;s retir&#233;") && !refused.text().contains("var st"));
    assert_eq!(
        second.get(&script).await.status,
        401,
        "la session est fermée, le droit rendu ne la rouvre pas"
    );
    assert_eq!(ws.next().await, Message::Gone, "le WebSocket deja ouvert se coupe aussi");
    assert_eq!(browser.get(&script).await.status, 401);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_interface_says_why_it_is_not_there() {
    // Le traitement est eteint : pas d'interface.
    let bench = setup().await.start().await;
    let admin = bench.login("admin").await;
    let (browser, _) = browser(&bench, &admin).await;
    let off = browser.get(PROXY).await;
    assert_eq!(off.status, 503);
    let text = "L&#39;interface web n&#39;est pas disponible pour l&#39;instant (traitement : D&#201;SACTIV&#201;).";
    assert!(off.text().contains(text), "{}", off.text());
    bench.stop().await;

    // Un port ou personne n'ecoute.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let start = setup().await;
    let bench = start
        .start_with(|r| r.stereo_tool_ui_port = Some(Arc::new(move || Some(i32::from(closed)))))
        .await;
    let admin = bench.login("admin").await;
    let (browser, cookie) = self::browser(&bench, &admin).await;
    let broken = browser.get(PROXY).await;
    assert_eq!((broken.status, broken.header("cache-control")), (502, Some("no-store")));
    assert!(broken.text().contains("<h1>Stereo Tool ne r&#233;pond pas</h1>"));
    let ws = WsClient::open(port(&bench.api), &format!("{PROXY}ws"), &[("Cookie", &cookie)]).await;
    assert_eq!(ws.err().unwrap().status, 502);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_interface_that_opens_out_of_the_house_needs_https() {
    let mut start = setup().await;
    start.api.trusted_proxies = Some("127.0.0.1".into());
    let bench = start.start().await;
    let admin = bench.login("admin").await;
    let (inside, cookie) = browser(&bench, &admin).await;
    assert_eq!(inside.get(PROXY).await.status, 503);
    let outside = inside.with("X-Forwarded-For", "203.0.113.9");
    let refused = outside.get(PROXY).await;
    assert_eq!(refused.status, 403);
    assert!(refused.text().contains("Connexion chiffr&#233;e requise"));
    let ticket = admin.post(&at("stereotool/ui-ticket"), Value::Null).await.read("url");
    let https = Http::bare(&bench.api)
        .with("X-Forwarded-For", "203.0.113.9")
        .with("X-Forwarded-Proto", "https");
    let opened = https.get(&ticket).await;
    assert!(
        opened.read("header:set-cookie").contains("; secure; samesite=strict"),
        "{:?}",
        opened.headers
    );
    assert_eq!(https.with("Cookie", &cookie).get(PROXY).await.status, 503);
    bench.stop().await;
}

// ------------------------------------------------------------------ etat, bypass, licence, presets

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_status_is_readable_by_every_role_but_bypass_is_admin_only_persisted_and_audited() {
    let bench = setup().await.start().await;
    let status = bench.login("visiteur").await.get(&at("stereotool")).await.json();
    assert_eq!(status["state"], 0, "traitement integre desactive tant qu'il n'est pas active");
    assert_eq!(status["stateLabel"], "DÉSACTIVÉ");
    assert_eq!(status["licenceText"], "Licence non enregistrée (Stereo Tool ajoute son annonce)");

    let bypass = |on: bool| json!({ "bypass": on });
    for user in ["visiteur", "julie", "prog"] {
        let refused = bench.login(user).await.post(&at("stereotool/bypass"), bypass(true)).await;
        assert_eq!(refused.status, 403, "{user} : bypass réservé à l'administrateur");
    }
    let admin = bench.login("admin").await;
    let on = admin.post(&at("stereotool/bypass"), bypass(true)).await;
    assert_eq!(on.json()["bypassRequested"], true);
    let settings = ServerSettingsStore::new(&bench.database.db);
    let kept = settings.get(&ServerSettingsStore::stereo_tool_bypass_key("RADIO")).await.unwrap();
    assert_eq!(kept.as_deref(), Some("on"), "le bypass survit au redemarrage");
    assert!(tool(&bench).status().bypass_requested);
    let off = admin.post(&at("stereotool/bypass"), bypass(false)).await;
    assert_eq!(off.json()["bypassRequested"], false);
    assert_eq!(
        log(&bench, "stereotool.bypass").await,
        [
            ("bypass activé : son brut à l'antenne".into(), true),
            ("bypass retiré : retour au traité".into(), true)
        ]
    );
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_licence_is_write_only_never_returned_never_audited_and_stored_for_the_server_only() {
    const KEY: &str = "<ABCD-EFGH-IJKL-MNOP-9876>";
    let bench = setup().await.start().await;
    let admin = bench.login("admin").await;
    let put = admin.put(&at("stereotool/licence"), json!({ "key": KEY })).await;
    assert_eq!(put.status, 200);
    assert!(!put.text().contains("ABCD") && put.text().contains("9876"));
    let status = admin.get(&at("stereotool")).await;
    assert!(!status.text().contains("ABCD"), "la licence n'est jamais relue");
    let status = status.json();
    assert_eq!(status["licenceRegistered"], true);
    assert_eq!(status["licenceSuffix"], "9876");
    assert_eq!(status["licenceText"], "Licence enregistrée (se termine par …9876)");
    let file = tool(&bench).store().licence_path();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        KEY,
        "seul le serveur la lit, pour la passer a stereo_tool_cmd"
    );
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    let written = std::fs::read_to_string(tool(&bench).store().status_path()).unwrap();
    assert!(!written.contains("ABCD"), "status.json (lu par la ligne de commande) non plus");

    let bad = admin.put(&at("stereotool/licence"), json!({ "key": "pas une cle" })).await;
    assert_eq!((bad.status, bad.read("error").as_str()), (400, "clé refusée"));
    assert!(bad.text().contains("chevrons"));
    let prog = bench.login("prog").await;
    assert_eq!(
        prog.put(&at("stereotool/licence"), json!({ "key": "<AUTRE-CLE-0000>" }))
            .await
            .status,
        403
    );
    for _ in 0..2 {
        let cleared = admin.delete(&at("stereotool/licence")).await;
        assert_eq!(cleared.json()["licenceRegistered"], false);
    }
    assert!(!file.exists());
    assert_eq!(
        log(&bench, "stereotool.licence").await,
        [
            ("licence enregistrée (se termine par …9876)".into(), true),
            ("clé refusée (forme)".into(), false),
            ("licence retirée".into(), true),
            ("aucune licence à retirer".into(), true)
        ]
    );
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_sts_upload_is_checked_kept_in_a_history_of_ten_and_the_active_one_downloads() {
    const PRESET: &str = "[Stereo Tool Configuration]\nVersion=11.05\n[Multiband]\nEnabled=1\n";
    let bench = setup().await.start().await;
    let admin = bench.login("admin").await;
    let none = admin.get(&at("stereotool/sts")).await;
    assert_eq!((none.status, none.read("error").as_str()), (404, "aucun preset"));
    let refused = upload(&admin, "stereo_tool_cmd.sts", "\u{7f}ELF\u{2}\u{1}\u{1}\0\0\0\0\0\0\0\0\0\0\0\0\0").await;
    assert_eq!((refused.status, refused.read("error").as_str()), (400, "preset refusé"));
    assert!(refused.read("detail").contains("programme Linux"), "{}", refused.text());

    let sent = upload(&admin, "preset principal 2024.sts", PRESET).await;
    assert_eq!(sent.status, 200, "{}", sent.text());
    assert_eq!(sent.read("sts.name"), "preset principal 2024.sts");
    assert_eq!(sent.json()["warnings"], json!([]));
    assert!(sent.read("message").contains("enregistré"));
    let status = admin.get(&at("stereotool")).await;
    assert_eq!(status.read("activeSts.name"), "preset principal 2024.sts");
    let copy = admin.with("Range", "bytes=0-3").get(&at("stereotool/sts")).await;
    assert_eq!((copy.status, copy.text().as_str()), (200, PRESET), "toujours en entier");
    assert_eq!(copy.header("content-type"), Some("application/octet-stream"));
    assert_eq!(
        copy.header("content-disposition"),
        Some("attachment; filename=\"preset principal 2024.sts\"; filename*=UTF-8''preset%20principal%202024.sts")
    );
    assert_eq!(copy.header("accept-ranges"), None);
    let seen = admin.with("If-Modified-Since", copy.header("last-modified").unwrap());
    assert_eq!(seen.get(&at("stereotool/sts")).await.status, 304);

    let cut = admin
        .send(
            "POST",
            &at("stereotool/sts?fileName=coupe.sts&length=4000"),
            "application/octet-stream",
            PRESET,
        )
        .await;
    assert_eq!(cut.status, 400);
    assert!(cut.read("detail").starts_with("Envoi incomplet"), "{}", cut.text());

    for i in 0..11 {
        let sent = upload(&admin, &format!("essai {i}.sts"), &format!("[Stereo Tool]\nEssai={i}\n")).await;
        assert_eq!(sent.status, 200, "{}", sent.text());
    }
    let history = admin.get(&at("stereotool/sts/history")).await;
    assert_eq!(history.json().as_array().unwrap().len(), 10, "les 10 derniers presets sont gardes");
    assert_eq!(history.read("0.name"), "essai 10.sts");
    assert_eq!(history.json()[0]["isActive"], true);
    assert_eq!(std::fs::read_dir(tool(&bench).store().sts_directory()).unwrap().count(), 10);
    let file = history.read("3.fileName");
    let back = admin.post(&at(&format!("stereotool/sts/activate?file={file}")), Value::Null).await;
    assert_eq!(back.status, 200, "{}", back.text());
    let status = admin.get(&at("stereotool")).await;
    assert_eq!(
        status.read("activeSts.name"),
        history.read("3.name"),
        "retour arriere sur un preset garde"
    );
    let unknown = admin.post(&at("stereotool/sts/activate?file=absent.sts"), Value::Null).await;
    assert!([400, 404, 409].contains(&unknown.status), "{}", unknown.text());
    let activations = log(&bench, "stereotool.sts.activate").await;
    assert_eq!(activations, [(file, true), ("absent.sts".into(), false)]);
    let missing = admin.post(&at("stereotool/sts/activate"), Value::Null).await;
    assert_eq!((missing.status, missing.body.len()), (400, 0));

    let julie = bench.login("julie").await;
    assert_eq!(upload(&julie, "a.sts", PRESET).await.status, 403);
    let uploads = log(&bench, "stereotool.sts.upload").await;
    assert!(uploads.iter().any(|(d, ok)| !ok && d.contains("programme Linux")));
    let downloads = log(&bench, "stereotool.sts.download").await;
    assert_eq!(downloads[0], (format!("preset principal 2024.sts ({} octets)", PRESET.len()), true));
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_encoders_the_status_says_so_and_nothing_can_be_set() {
    let bench = Setup::new().await.start().await;
    let admin = bench.login("admin").await;
    let status = admin.get(&at("stereotool")).await;
    assert_eq!(
        status.json(),
        json!({ "enabled": false, "state": 0, "stateLabel": "DÉSACTIVÉ", "detail": "Traitement intégré indisponible sur ce serveur (encodeurs désactivés).",
                "bypassRequested": false, "processRunning": false, "binaryFound": false, "binaryPath": null, "webPort": null, "uiAvailable": false, "latencyMs": null,
                "outputDelayMs": 0, "marginMs": null, "restarts": 0, "stateSinceUtc": null, "lastError": null, "activeSts": null, "licenceRegistered": false,
                "licenceSuffix": null, "licenceUpdatedUtc": null, "licenceText": "Licence non enregistrée (Stereo Tool ajoute son annonce)" })
    );
    let refused = json!({ "error": "traitement intégré indisponible", "detail": "ce serveur tourne sans encodeurs (--no-encoders) : rien à traiter" });
    for answer in [
        admin.post(&at("stereotool/bypass"), json!({ "bypass": true })).await,
        admin.get(&at("stereotool/sts")).await,
        admin.get(&at("stereotool/sts/history")).await,
        upload(&admin, "a.sts", "x").await,
        admin.post(&at("stereotool/sts/activate?file=a"), Value::Null).await,
        admin.put(&at("stereotool/licence"), json!({ "key": "<A-B>" })).await,
        admin.delete(&at("stereotool/licence")).await,
        admin.post(&at("stereotool/ui-ticket"), Value::Null).await,
    ] {
        let body = answer.json();
        assert_eq!(answer.status, 409);
        assert_eq!((&body["error"], &body["detail"]), (&refused["error"], &refused["detail"]));
    }
    // Une station tenue ailleurs, une station inconnue.
    let elsewhere = admin.get("/api/stations/AUTRE/stereotool").await;
    assert_eq!((elsewhere.status, elsewhere.read("code").as_str()), (404, "station_not_hosted"));
    assert_eq!(admin.get("/api/stations/RIEN/stereotool").await.read("error"), "station inconnue");
    assert_eq!(Http::new(&bench.api).get(&at("stereotool")).await.status, 401);
    bench.stop().await;
}

/// Un faux stereo_tool_cmd qui rend ce qu'il recoit.
fn fake_tool(bench: &Bench) -> String {
    let path = bench.database.dir.write("faux-stereo-tool", "#!/bin/sh\nexec cat\n");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_preset_sent_through_the_api_restarts_stereo_tool_with_it_and_with_the_licence() {
    let bench = setup().await.start().await;
    let admin = bench.login("admin").await;
    // Licence d'abord (traitement encore desactive), puis activation : le premier demarrage la recoit deja.
    let licence = admin
        .put(&at("stereotool/licence"), json!({ "key": "<ABCD-EFGH-IJKL-4321>" }))
        .await;
    assert_eq!(licence.status, 200);
    let settings = ServerSettingsStore::new(&bench.database.db);
    for (key, value) in [
        (ServerSettingsStore::stereo_tool_command_key("RADIO"), fake_tool(&bench)),
        (ServerSettingsStore::stereo_tool_web_port_key("RADIO"), "0".into()),
        (ServerSettingsStore::stereo_tool_enabled_key("RADIO"), "on".into()),
    ] {
        settings.set(&key, &value).await.unwrap();
    }
    let tool = tool(&bench);
    tool.reload().await.unwrap();
    eventually("le faux stereo_tool_cmd tourne", 30, async || tool.engine().status().running).await;
    let first = tool.engine().status();
    let command = first.command.unwrap();
    assert!(command.contains("-k <…4321>") && !command.contains("ABCD"), "{command}");

    let sent = upload(&admin, "nouveau.sts", "[Stereo Tool]\nPreset=nouveau\n").await;
    assert!(sent.read("message").contains("redémarre"), "{}", sent.text());
    let file = sent.read("sts.fileName");
    eventually("Stereo Tool relance avec le preset", 30, async || {
        let s = tool.engine().status();
        s.running && s.process_id != first.process_id && s.command.is_some_and(|c| c.contains(&file))
    })
    .await;
    let second = tool.engine().status();
    let command = second.command.unwrap();
    assert!(
        command.contains("-s ") && command.contains("-k <…4321>"),
        "la licence est repassee a chaque demarrage : {command}"
    );
    assert_eq!(second.restarts, 0, "un changement de preset n'est pas une panne");
    assert_ne!(admin.get(&at("stereotool")).await.json()["state"], 0);
    bench.stop().await;
}

// ------------------------------------------------------------------ sorties de diffusion

fn output(port: u16, password: Option<&str>) -> Value {
    json!({ "id": 0, "name": "principal", "isEnabled": true, "serverKind": StreamServerKind::Icecast2, "host": "127.0.0.1", "port": port, "mount": "/live",
            "user": "source", "password": password, "codec": StreamCodec::Mp3, "bitrateKbps": 128, "sampleRate": 48000, "channels": 2, "streamName": "Ma radio",
            "isPublic": false, "metadataMode": 0, "metadataDelaySeconds": 8, "signalSource": 1 })
}

fn with(mut output: Value, name: &str, value: impl Into<Value>) -> Value {
    output[name] = value.into();
    output
}

fn mini(password: &str) -> MiniIcecastServer {
    let mini = MiniIcecastServer::new(0, "source", password);
    mini.set_refuse_busy_mount(true);
    mini.start().unwrap();
    mini
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn outputs_never_return_passwords_keep_them_when_omitted_and_apply_live_to_that_encoder_only() {
    let Some(ffmpeg) = FfmpegDecoderFactory::locate() else {
        eprintln!("test ignore : ffmpeg introuvable");
        return;
    };
    const SECRET: &str = "motdepasse-source";
    let mini = mini(SECRET);
    let mut start = setup().await;
    start.station.ffmpeg_path = ffmpeg.to_str().unwrap().into();
    let bench = start.start().await;
    let admin = bench.login("admin").await;
    let saved = admin.put(&at("outputs"), output(mini.port(), Some(SECRET))).await;
    assert_eq!(saved.status, 200, "{}", saved.text());
    assert_eq!(saved.json()["passwordSet"], true);
    let id = saved.json()["id"].as_i64().unwrap();
    assert!(
        !admin.get(&at("outputs")).await.text().contains(SECRET),
        "le mot de passe est en ecriture seule"
    );
    let visiteur = bench.login("visiteur").await;
    assert!(!visiteur.get(&at("encoders")).await.text().contains(SECRET));
    assert_eq!(visiteur.get(&at("outputs")).await.status, 403);

    // Appliquee a chaud : l'encodeur demarre et se connecte sans redemarrer le serveur.
    eventually("la sortie se connecte", 60, async || mini.source_connections() == 1).await;
    assert_eq!(mini.last_mount().as_deref(), Some("/live"));
    assert!(admin.get(&at("outputs")).await.json()[0]["status"].is_object());

    // Modification sans mot de passe : celui enregistre reste ; l'encodeur redemarre (nouvelle connexion source).
    let changed = with(with(output(mini.port(), None), "id", id), "bitrateKbps", 96);
    assert_eq!(admin.put(&at("outputs"), changed.clone()).await.status, 200);
    let profiles = EncoderProfileService::new(&bench.database.db);
    let kept = profiles.get_by_id(bench.station_id, id).await.unwrap().unwrap();
    assert_eq!((kept.password.as_str(), kept.bitrate_kbps), (SECRET, 96));
    eventually("cette sortie redemarre", 60, async || mini.source_connections() == 2).await;
    eventually("elle diffuse", 60, async || {
        let test = admin.post(&at("outputs/test"), changed.clone()).await;
        test.json()["outcome"] == 8
    })
    .await;

    let double = admin.put(&at("outputs"), output(mini.port(), Some("x"))).await;
    assert!(double.read("detail").contains("s'appelle déjà"), "{}", double.text());
    assert_eq!(admin.delete(&at(&format!("outputs/{id}"))).await.json(), true);
    assert_eq!(admin.get(&at("outputs")).await.json(), json!([]));
    let saves = log(&bench, "output.save").await;
    assert!(
        saves
            .iter()
            .any(|(d, _)| d.contains("mot de passe modifié") && d.contains("(création)")),
        "{saves:?}"
    );
    let deletes = log(&bench, "output.delete").await;
    assert!(deletes[0].0.starts_with("principal"));
    assert!(saves.iter().chain(&deletes).all(|(d, _)| !d.contains(SECRET)));
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_connection_test_reports_a_refused_password_a_busy_mount_dns_and_refusal_in_plain_french() {
    let mini = mini("bon-mot-de-passe");
    let bench = setup().await.start().await;
    let admin = bench.login("admin").await;
    let good = output(mini.port(), Some("bon-mot-de-passe"));
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    // Une autre source tient deja le point de montage.
    let holder = {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", mini.port())).await.unwrap();
        let basic = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "source:bon-mot-de-passe");
        let head = format!("SOURCE /occupe HTTP/1.0\r\nAuthorization: Basic {basic}\r\nContent-Type: audio/mpeg\r\n\r\n");
        s.write_all(head.as_bytes()).await.unwrap();
        let mut answer = [0; 12];
        s.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer[8..], b" 200");
        s
    };
    let before = mini.bytes_received();
    for (sent, outcome, message) in [
        (good.clone(), 0, "Connexion réussie"),
        (output(mini.port(), Some("mauvais")), 1, "Mot de passe refusé"),
        (with(good.clone(), "mount", "/occupe"), 2, "déjà utilisé"),
        (output(closed, Some("x")), 5, "Connexion refusée"),
        (
            with(output(80, Some("x")), "host", "serveur-introuvable.invalid"),
            3,
            "Adresse introuvable",
        ),
        (with(good.clone(), "host", ""), 9, ""),
    ] {
        let answer = admin.post(&at("outputs/test"), sent).await;
        let result = answer.json();
        assert_eq!((answer.status, &result["outcome"]), (200, &json!(outcome)), "{result}");
        assert!(result["message"].as_str().unwrap().contains(message), "{result}");
        assert_eq!(result["success"], outcome == 0);
    }
    assert_eq!(mini.bytes_received(), before, "le test ne diffuse rien");
    drop(holder);
    let prog = bench.login("prog").await;
    assert_eq!(prog.post(&at("outputs/test"), good).await.status, 403);
    assert_eq!(log(&bench, "output.test").await.len(), 6);
    bench.stop().await;
}
