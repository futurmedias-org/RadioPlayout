//! Les pages de l'administration, telles qu'un navigateur les recoit du serveur Rust et du vrai serveur C# : memes structures, classes, textes, liens, champs,
//! redirections, messages, cookies et codes, dans plusieurs etats et pour chaque role.
//!
//! `tests/golden/admin` vient du serveur C#. Pour le reecrire : compiler `rust/tools/reference-server-api`, puis
//! `RADIO_ADMIN_REFERENCE=<dossier>/Radio.Server.Tests.dll cargo test -p radio-server-api --test admin_pages`. Les memes visites se jouent alors contre lui.

mod common;
#[path = "common/html.rs"]
mod html;
#[path = "common/site.rs"]
mod site;
/// Les faux services de `radio-server-core` : un stockage S3, et ce serveur HTTP pour Discord.
#[allow(dead_code)]
#[path = "."]
mod fakes {
    #[path = "../../radio-server-core/tests/common/fake_s3.rs"]
    pub mod fake_s3;
    #[path = "../../radio-server-core/tests/common/http.rs"]
    pub mod http;
}

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Days, TimeDelta, Utc};
use common::{TestDatabase, account, sql};
use fakes::fake_s3::{self, FakeS3};
use fakes::http::{HttpServer, Reply, Request, Response};
use radio_contracts::{
    ClockDto, ClockSlotDto, ClockSlotKind, DateTime, GridAssignmentDto, PermissionRuleDto, PickSourceDto, UserRole, UserUpsertRequest,
};
use radio_server_api::security::UserService;
use radio_server_core::airchecks::AircheckS3SettingsStore;
use radio_server_core::grid_time::find_time_zone;
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::scheduling_service::GenerationOptions;
use radio_server_data::{MediaItem, ServerSettingsStore, hash_path, params};
use serde_json::json;
use site::{Browser, Line, PASSWORD, Site};

/// Stations « RADIO » et « AUTRE », un compte par role.
async fn base() -> TestDatabase {
    let base = TestDatabase::new().await;
    station(&base, "RADIO", "Radio de démonstration").await;
    station(&base, "AUTRE", "L'autre <radio> & Cie").await;
    for (name, role, stations) in [
        ("admin", UserRole::Admin, &[][..]),
        ("limite", UserRole::Admin, &["RADIO"]),
        ("prog", UserRole::Programmer, &["RADIO"]),
        ("anim", UserRole::Host, &["RADIO", "AUTRE"]),
        ("visiteur", UserRole::Observer, &[]),
    ] {
        add_account(&base, account(name, Some(PASSWORD), role, stations)).await;
    }
    base
}

async fn station(base: &TestDatabase, code: &str, name: &str) {
    let name = name.replace('\'', "''");
    let insert = format!(
        "INSERT INTO `Stations` (`Code`, `Name`, `TimeZone`, `IsEnabled`, `CreatedAt`) VALUES ('{code}', '{name}', 'Europe/Paris', 1, '2024-03-05 10:20:30')"
    );
    sql(&base.db, &insert).await;
}

async fn add_account(base: &TestDatabase, account: UserUpsertRequest) {
    UserService::new(&base.db).upsert(&account, None).await.unwrap();
}

#[tokio::test]
async fn connexion() {
    let base = base().await;
    let mut off = account("ancien", Some(PASSWORD), UserRole::Host, &[]);
    off.is_enabled = false;
    add_account(&base, off).await;
    let site = Site::start(&base, json!({})).await;
    let mut b = site.browser("anonyme");
    b.open("/admin").await;
    b.open("/admin/journal?compte=a%26b&station=2").await;
    b.submit("Se connecter", &[]).await;
    b.submit("Se connecter", &[("Username", "admin"), ("Password", "faux")]).await;
    b.submit("Se connecter", &[("Username", "<b>inconnu"), ("Password", "faux")]).await;
    b.submit("Se connecter", &[("Username", "ancien"), ("Password", PASSWORD)]).await;
    b.submit("Se connecter", &[("Username", " admin "), ("Password", PASSWORD)]).await;
    b.open("/admin/login").await;
    b.open("/admin/refus?droit=stations.creer").await;
    b.open("/admin/refus?droit=%3Cscript%3E").await;
    b.open("/admin/refus").await;
    b.submit("Toujours sombre", &[]).await;
    b.submit("Toujours clair", &[]).await;
    b.submit("Suivre le système", &[]).await;
    b.ask("GET", "/admin/logout").await;
    b.ask("GET", "/admin/theme").await;
    b.ask("GET", "/admin/absente").await;
    b.ask("HEAD", "/admin").await;
    b.ask("POST", "/admin/logout").await;
    b.open("/admin").await;
    b.submit("Se déconnecter", &[]).await;
    b.open("/admin").await;
    // Une adresse d'un autre site ne se suit pas.
    b.open("/admin/login?rd=https%3A%2F%2Fmechant.test%2Fadmin").await;
    b.submit("Se connecter", &[("Username", "visiteur"), ("Password", PASSWORD)]).await;
    site.finish("connexion").await;
}

/// Chaque page, pour chaque role.
#[tokio::test]
async fn roles() {
    let base = base().await;
    let site = Site::start(&base, json!({})).await;
    for who in ["visiteur", "anim", "prog", "limite", "admin"] {
        let mut b = site.login(who).await;
        for page in [
            "",
            "/stations",
            "/diffusion",
            "/diffusion/sortie",
            "/stereotool",
            "/piges",
            "/piges/s3",
            "/mediatheque",
            "/voicetracks",
            "/alertes",
            "/alertes/webhook",
            "/comptes",
            "/comptes/visiteur",
            "/journal",
            "/postes",
            "/telecharger",
            "/mon-compte",
        ] {
            b.open(&format!("/admin{page}")).await;
            b.ask("GET", &format!("/admin{page}?station=AUTRE")).await;
        }
    }
    site.finish("roles").await;
}

#[tokio::test]
async fn comptes() {
    let base = base().await;
    let site = Site::start(
        &base,
        json!({ "applications": [{ "id": "wiki", "label": "Wiki <interne>", "url": "https://wiki.test/?a=1&b=2" }] }),
    )
    .await;
    let mut b = site.login("admin").await;
    b.open("/admin/comptes").await;
    b.submit("Créer le compte", &[]).await;
    let new = [
        ("NewUsername", "zoé"),
        ("NewDisplayName", "Zoé \"Z\" <b>&"),
        ("NewPassword", "motdepasse9"),
        ("NewConfirm", "autre"),
    ];
    b.submit("Créer le compte", &new).await;
    let new = [
        ("NewUsername", "zoe"),
        ("NewDisplayName", "Zoé \"Z\" <b>&"),
        ("NewPassword", "motdepasse9"),
        ("NewConfirm", "motdepasse9"),
        ("NewCopyFrom", "anim"),
    ];
    b.submit("Créer le compte", &new).await;
    b.open("/admin/comptes").await;
    b.submit("Créer le compte", &new).await;
    b.open("/admin/comptes/inconnu").await;
    b.open("/admin/comptes/admin").await;
    b.open("/admin/comptes/PROG").await;
    b.submit("Enregistrer", &[("DisplayNameInput", " Programmation "), ("!EnabledInput", "")])
        .await;
    b.submit("Enregistrer les droits", &[]).await;
    b.submit("Copier", &[]).await;
    b.submit("Copier", &[("CopyFrom", "visiteur")]).await;
    b.submit("Réinitialiser", &[("ResetPassword", "court"), ("ResetConfirm", "court")])
        .await;
    b.submit(
        "Réinitialiser",
        &[("ResetPassword", "motdepasse5"), ("ResetConfirm", "motdepasse6")],
    )
    .await;
    b.submit(
        "Réinitialiser",
        &[("ResetPassword", "motdepasse5"), ("ResetConfirm", "motdepasse5")],
    )
    .await;
    b.submit("Supprimer", &[]).await;
    b.submit("Supprimer", &[("ConfirmDelete", "true")]).await;
    b.open("/admin/comptes/admin").await;
    b.submit("Enregistrer", &[("!EnabledInput", "")]).await;
    b.open("/admin/comptes/zoe").await;
    b.submit("Enregistrer les droits", &[("SuperInput", "true")]).await;
    // Un compte limite gere les comptes, dans la limite de ses droits.
    let mut b = site.login("limite").await;
    b.open("/admin/comptes").await;
    b.open("/admin/comptes/anim").await;
    b.submit("Enregistrer les droits", &[("SuperInput", "true")]).await;
    b.submit("Copier", &[("CopyFrom", "admin")]).await;
    b.open("/admin/comptes/admin").await;
    site.finish("comptes").await;
}

/// Regles fines : choix rapide, detail, exception d'une station, joker d'application ; et ce qu'un compte qui n'a pas tout peut accorder.
#[tokio::test]
async fn droits() {
    let base = base().await;
    let rule = |pattern: &str, station: Option<&str>, deny: bool| PermissionRuleDto {
        pattern: pattern.into(),
        station: station.map(Into::into),
        deny,
    };
    for (name, rules) in [
        ("neuf", vec![]),
        (
            "chef",
            vec![
                rule("comptes.*", None, false),
                rule("antenne.voir", None, false),
                rule("piges.*", Some("RADIO"), false),
            ],
        ),
        ("lecteur", vec![rule("comptes.voir", None, false)]),
        (
            "etroit",
            vec![
                rule("diffusion.sorties", Some("RADIO"), false),
                rule("serveur.journal", None, false),
            ],
        ),
        (
            "refuse",
            vec![
                rule("*", None, false),
                rule("antenne.*", Some("AUTRE"), true),
                rule("comptes.supprimer", None, true),
            ],
        ),
    ] {
        let request = UserUpsertRequest {
            rules: Some(rules),
            is_super_admin: Some(false),
            ..account(name, Some(PASSWORD), UserRole::Observer, &[])
        };
        UserService::new(&base.db).change(&request, None).await.unwrap();
    }
    // Une application retiree depuis garde ses regles.
    let gone = "INSERT INTO `UserPermissions` (`UserId`, `Pattern`, `Station`, `Deny`) SELECT `Id`, 'application.disparue', '', 0 FROM `Users` WHERE `Username` = 'etroit'";
    sql(&base.db, gone).await;
    let site = Site::start(
        &base,
        json!({ "applications": [{ "id": "wiki", "label": "Wiki", "url": "https://wiki.test/" }] }),
    )
    .await;
    let mut b = site.login("admin").await;
    b.open("/admin/comptes").await;
    b.open("/admin/comptes/neuf").await;
    let choices = [
        ("c|*|antenne", "all"),
        ("c|*|piges", "custom"),
        ("p|*|piges.ecouter", "allow"),
        ("p|*|piges.telecharger", "deny"),
        ("c|AUTRE|antenne", "none"),
        ("c|RADIO|cartwall", "all"),
    ];
    b.submit("Enregistrer les droits", &choices).await;
    b.submit("Enregistrer les droits", &[]).await;
    b.submit(
        "Enregistrer les droits",
        &[
            ("c|*|antenne", "faux"),
            ("c|AUTRE|antenne", "inherit"),
            ("p|*|piges.ecouter", "faux"),
        ],
    )
    .await;
    b.submit("Enregistrer les droits", &[("SuperInput", "true")]).await;
    b.submit("Enregistrer les droits", &[("!SuperInput", "")]).await;
    b.submit("Copier", &[("CopyFrom", "refuse")]).await;
    b.submit("Copier", &[("CopyFrom", "admin")]).await;
    b.submit("Copier", &[("CopyFrom", "inconnu")]).await;
    for who in ["etroit", "refuse", "prog"] {
        b.open(&format!("/admin/comptes/{who}")).await;
        b.submit("Enregistrer les droits", &[]).await;
    }
    b.forge("/admin/comptes/admin?handler=Rights", &[("SuperInput", "false")]).await;
    b.forge("/admin/comptes/admin?handler=Delete", &[("ConfirmDelete", "true")]).await;
    b.forge("/admin/comptes/admin?handler=Copy", &[("CopyFrom", "neuf")]).await;
    b.forge(
        "/admin/comptes/admin?handler=Password",
        &[("ResetPassword", "motdepasse5"), ("ResetConfirm", "motdepasse5")],
    )
    .await;
    b.forge("/admin/comptes/absent?handler=Rights", &[("c|*|antenne", "all")]).await;

    let mut b = site.login("chef").await;
    b.open("/admin/comptes").await;
    b.submit(
        "Créer le compte",
        &[("NewUsername", "sans"), ("NewPassword", PASSWORD), ("NewConfirm", PASSWORD)],
    )
    .await;
    b.open("/admin/comptes").await;
    b.submit(
        "Créer le compte",
        &[
            ("NewUsername", "trop"),
            ("NewPassword", PASSWORD),
            ("NewConfirm", PASSWORD),
            ("NewCopyFrom", "prog"),
        ],
    )
    .await;
    b.open("/admin/comptes/prog").await;
    b.forge("/admin/comptes/prog?handler=Rights", &[("SuperInput", "true")]).await;
    b.forge("/admin/comptes/prog?handler=Rights", &[("c|*|antenne", "all")]).await;
    b.forge("/admin/comptes/sans?handler=Copy", &[("CopyFrom", "anim")]).await;
    b.open("/admin/comptes/admin").await;
    for (handler, fields) in [
        ("Save", &[("DisplayNameInput", "Pirate")][..]),
        ("Rights", &[("c|*|antenne", "none")]),
        ("Copy", &[("CopyFrom", "sans")]),
        ("Password", &[("ResetPassword", "motdepasse5"), ("ResetConfirm", "motdepasse5")]),
        ("TotpReset", &[("ConfirmTotpReset", "true")]),
        ("Delete", &[("ConfirmDelete", "true")]),
    ] {
        b.forge(&format!("/admin/comptes/admin?handler={handler}"), fields).await;
    }
    b.open("/admin/comptes/chef").await;
    b.forge(
        "/admin/comptes/chef?handler=Rights",
        &[("SuperInput", "true"), ("c|*|antenne", "all")],
    )
    .await;

    for who in ["lecteur", "etroit", "refuse", "sans", "neuf"] {
        let mut b = site.login(who).await;
        b.open("/admin").await;
        b.open("/admin/mon-compte").await;
        b.open("/admin/comptes").await;
        b.open("/admin/comptes/prog").await;
        b.open("/admin/diffusion?station=RADIO").await;
        b.open("/admin/diffusion?station=AUTRE").await;
    }
    site.dump(
        "`Users` ORDER BY `Id`",
        "`Username`, `Role`, `IsSuperAdmin`, `AllowedStations`, `IsEnabled`",
    )
    .await;
    let rules = "`UserPermissions` ORDER BY `UserId`, `Pattern`, `Station`";
    site.dump(rules, "`UserId`, `Pattern`, `Station`, `Deny`").await;
    site.finish("droits").await;
}

#[tokio::test]
async fn mon_compte() {
    let base = base().await;
    let site = Site::start(&base, json!({})).await;
    let mut b = site.login("anim").await;
    b.open("/admin/mon-compte").await;
    b.submit("Changer le mot de passe", &[]).await;
    b.submit(
        "Changer le mot de passe",
        &[("Current", "faux"), ("NewPassword", "motdepasse7"), ("Confirm", "motdepasse7")],
    )
    .await;
    b.submit(
        "Changer le mot de passe",
        &[("Current", PASSWORD), ("NewPassword", "motdepasse7"), ("Confirm", "motdepasse8")],
    )
    .await;
    b.submit(
        "Changer le mot de passe",
        &[("Current", PASSWORD), ("NewPassword", "court"), ("Confirm", "court")],
    )
    .await;
    b.submit(
        "Changer le mot de passe",
        &[("Current", PASSWORD), ("NewPassword", "motdepasse7"), ("Confirm", "motdepasse7")],
    )
    .await;
    b.open("/admin/mon-compte").await;
    site.finish("mon-compte").await;
}

#[tokio::test]
async fn stations() {
    let base = base().await;
    let site = Site::start(&base, json!({ "icecast": "https://flux.example.org" })).await;
    let mut b = site.login("admin").await;
    b.open("/admin/stations").await;
    b.submit(
        "Créer la station",
        &[("Code", "é"), ("Name", "Radio <b>"), ("TimeZone", "Europe/Paris")],
    )
    .await;
    b.submit("Créer la station", &[("Code", "TROIS"), ("Name", ""), ("TimeZone", "Mars/Olympus")])
        .await;
    b.submit(
        "Créer la station",
        &[("Code", "TROIS"), ("Name", "Troisième"), ("TimeZone", "America/Montreal")],
    )
    .await;
    b.submit("Créer la station", &[("Code", "trois"), ("Name", "Troisième"), ("TimeZone", "")])
        .await;
    b.submit("Désactiver", &[]).await;
    b.submit("Activer", &[]).await;
    b.submit("Enregistrer#2", &[("Name", "Radio & fils"), ("TimeZone", "Europe/Brussels")])
        .await;
    b.submit("Enregistrer#2", &[("Name", ""), ("TimeZone", "Mars/Olympus")]).await;
    b.submit("Supprimer définitivement#3", &[("ConfirmCode", "trois")]).await;
    b.submit("Supprimer définitivement#3", &[("ConfirmCode", "TROIS")]).await;
    b.forge("/admin/stations?handler=Delete", &[("Code", "TROIS"), ("ConfirmCode", "TROIS")])
        .await;
    b.forge("/admin/stations?handler=Update", &[("Code", "ABSENTE")]).await;
    b.open("/admin/stations").await;
    b.forge("/admin/stations?handler=Retry", &[("Code", "RADIO")]).await;
    let mut b = site.login("limite").await;
    b.open("/admin/stations").await;
    site.finish("stations").await;
}

/// Plusieurs stations par processus : chaque etat, sa raison, et le suivi apres une action.
#[tokio::test]
async fn plusieurs_stations() {
    let base = base().await;
    for code in ["PANNE", "TENACE", "ATTENTE", "DEBUT", "FIN", "ETEINTE"] {
        station(&base, code, &format!("Radio {code}")).await;
    }
    sql(&base.db, "UPDATE `Stations` SET `IsEnabled` = 0 WHERE `Code` = 'ETEINTE'").await;
    incidents(&base).await;
    let settings = json!({
        "mode": "list",
        "icecast": "https://flux.example.org",
        "states": {
            "RADIO": ["stopped", null, null],
            "PANNE": ["error", "démarrage en échec : dossier <absent>", "2026-02-03T04:05:06Z"],
            "TENACE": ["error", "panne tenace", null],
            "ATTENTE": ["pending", "limite de 8 stations atteinte", "2026-02-03T04:05:06Z"],
            "DEBUT": ["starting", null, "2026-02-03T04:05:06Z"],
            "FIN": ["stopping", "arrêt demandé", null]
        }
    });
    let site = Site::start(&base, settings).await;
    let mut b = site.login("admin").await;
    b.open("/admin").await;
    b.open("/admin?station=PANNE").await;
    b.open("/admin?station=absente").await;
    b.open("/admin/stations").await;
    b.open("/admin/stations?suivi=1").await;
    b.submit("Réessayer", &[]).await;
    b.open("/admin/stations").await;
    b.submit("Réessayer#2", &[]).await;
    b.submit("Réessayer#3", &[]).await;
    b.forge("/admin/stations?handler=Retry", &[("Code", "RADIO")]).await;
    b.submit("Désactiver", &[]).await;
    b.open("/admin/stations").await;
    b.submit("Enregistrer#2", &[("TimeZone", "Europe/Brussels")]).await;
    b.submit("Supprimer définitivement", &[("ConfirmCode", "RADIO")]).await;
    b.submit(
        "Créer la station",
        &[("Code", "NEUVE"), ("Name", "Radio neuve"), ("TimeZone", "Europe/Paris")],
    )
    .await;
    let mut b = site.login("anim").await;
    b.open("/admin").await;
    b.open("/admin?station=AUTRE").await;
    site.finish("plusieurs-stations").await;
}

async fn incidents(base: &TestDatabase) {
    for (n, kind) in [
        "silence",
        "reprise",
        "logger",
        "traitement",
        "autre <x>",
        "silence",
        "silence",
        "silence",
        "silence",
    ]
    .iter()
    .enumerate()
    {
        let insert = format!(
            "INSERT INTO `Incidents` (`StationId`, `AtUtc`, `Kind`, `Message`, `Source`) VALUES (1, datetime('now', '-{n} minutes'), '{kind}', 'Alerte n° {n} & suite', 'server')"
        );
        sql(&base.db, &insert).await;
    }
    sql(&base.db, "INSERT INTO `Incidents` (`StationId`, `AtUtc`, `Kind`, `Message`, `Source`) VALUES (2, '2026-03-04 05:06:07', 'silence', 'Trop vieille', 'server')").await;
}

const OUTPUT: [(&str, &str); 14] = [
    ("Input.Name", "Flux <principal>"),
    ("Input.ServerKind", "Icecast2"),
    ("Input.Host", "stream.example.com"),
    ("Input.Port", "8010"),
    ("Input.Mount", "/live"),
    ("Input.User", "source"),
    ("Input.Password", "secret-du-flux"),
    ("Input.Codec", "Mp3"),
    ("Input.BitrateKbps", "192"),
    ("Input.MetadataMode", "Immediate"),
    ("Input.StreamName", "Nom & co"),
    ("Input.Genre", ""),
    ("Input.Url", "https://radio.example.com"),
    ("Input.Description", "\"Description\""),
];

#[tokio::test]
async fn sorties() {
    let base = base().await;
    let site = Site::start(&base, json!({ "icecast": "https://flux.example.org" })).await;
    let mut b = site.login("admin").await;
    b.open("/admin/diffusion").await;
    b.open("/admin/diffusion?station=AUTRE").await;
    b.open("/admin/diffusion/sortie?station=RADIO").await;
    b.submit("Enregistrer", &[]).await;
    b.submit(
        "Enregistrer",
        &[
            ("Input.Name", "x"),
            ("Input.Host", "h"),
            ("Input.Port", "99999"),
            ("Input.Codec", "Flac"),
            ("Input.ServerKind", "Shoutcast"),
        ],
    )
    .await;
    b.submit(
        "Enregistrer",
        &[
            ("Input.Name", "x"),
            ("Input.Port", "abc"),
            ("Input.Codec", "Neuf"),
            ("Input.BitrateKbps", "77"),
        ],
    )
    .await;
    b.submit("Enregistrer", &OUTPUT).await;
    b.open("/admin/diffusion?station=RADIO").await;
    b.submit("Désactiver", &[]).await;
    b.submit("Activer", &[]).await;
    b.open("/admin/diffusion/sortie?station=RADIO&id=1").await;
    b.submit("Enregistrer", &[("Input.Password", ""), ("Input.RelayFromMount", "absent")])
        .await;
    b.submit(
        "Enregistrer",
        &[
            ("!Input.IsEnabled", ""),
            ("Input.IsPublic", "true"),
            ("Input.SignalSource", "Dry"),
            ("Input.MetadataMode", "Off"),
            ("Input.Channels", "1"),
        ],
    )
    .await;
    b.open("/admin/diffusion/sortie?station=RADIO").await;
    b.submit(
        "Enregistrer",
        &[
            ("Input.Name", "Maison"),
            ("Input.Host", "icecast"),
            ("Input.Port", "8000"),
            ("Input.Mount", "/radio"),
            ("Input.Password", "p"),
            ("Input.Codec", "Mp3"),
        ],
    )
    .await;
    b.open("/admin/diffusion/sortie?station=RADIO").await;
    b.submit(
        "Enregistrer",
        &[
            ("Input.Name", "Relayée"),
            ("Input.Host", "ailleurs.example.com"),
            ("Input.Password", "p"),
            ("Input.RelayFromMount", "/radio"),
        ],
    )
    .await;
    b.open("/admin/diffusion/sortie?station=RADIO").await;
    b.submit(
        "Enregistrer",
        &[
            ("Input.Name", "Flac"),
            ("Input.Host", "ailleurs.example.com"),
            ("Input.Codec", "Flac"),
            ("Input.MetadataMount", "/titres"),
        ],
    )
    .await;
    b.open("/admin/diffusion?station=RADIO").await;
    b.open("/admin/diffusion/sortie?station=RADIO&id=99").await;
    b.open("/admin/diffusion/sortie?station=AUTRE&id=1").await;
    b.open("/admin/diffusion/sortie?station=RADIO&id=2").await;
    b.submit("Supprimer", &[]).await;
    b.submit("Supprimer", &[("ConfirmDelete", "true")]).await;
    b.forge(
        "/admin/diffusion?station=RADIO&handler=Toggle",
        &[("OutputId", "99"), ("Enable", "true")],
    )
    .await;
    b.forge("/admin/diffusion/sortie?station=RADIO&handler=Disable", &[]).await;
    site.finish("sorties").await;
}

/// La sortie qui alimente le flux de secours : la perdre demande un second geste.
#[tokio::test]
async fn secours() {
    let base = base().await;
    let site = Site::start(&base, json!({ "icecast": "https://flux.example.org", "secours": "RADIO" })).await;
    let mut b = site.login("admin").await;
    b.open("/admin").await;
    b.open("/admin/diffusion").await;
    b.open("/admin/diffusion/sortie?station=RADIO").await;
    b.submit(
        "Enregistrer",
        &[
            ("Input.Name", "web"),
            ("Input.Host", "icecast"),
            ("Input.Port", "8000"),
            ("Input.Mount", "/radio"),
            ("Input.Password", "p"),
            ("Input.Codec", "Mp3"),
        ],
    )
    .await;
    b.open("/admin/diffusion/sortie?station=RADIO").await;
    b.submit(
        "Enregistrer",
        &[
            ("Input.Name", "Relayée"),
            ("Input.Host", "ailleurs.example.com"),
            ("Input.Password", "p"),
            ("Input.RelayFromMount", "/radio"),
        ],
    )
    .await;
    b.open("/admin").await;
    b.open("/admin/diffusion?station=RADIO").await;
    b.forge(
        "/admin/diffusion?station=RADIO&handler=Toggle",
        &[("OutputId", "1"), ("Enable", "false")],
    )
    .await;
    b.submit("Désactiver la sortie", &[]).await;
    b.submit("Enregistrer", &[("Input.Mount", "/ailleurs"), ("Input.Password", "nouveau")])
        .await;
    b.submit("Désactiver la sortie", &[("ConfirmSecours", "true")]).await;
    b.open("/admin/diffusion?station=RADIO").await;
    b.submit("Activer", &[]).await;
    b.open("/admin/diffusion/sortie?station=RADIO&id=1").await;
    b.submit("Enregistrer", &[("Input.Mount", "/ailleurs"), ("ConfirmSecours", "true")])
        .await;
    b.submit("Enregistrer", &[("Input.Mount", "/radio")]).await;
    b.submit("Supprimer", &[("ConfirmDelete", "true")]).await;
    b.open("/admin").await;
    site.finish("secours").await;
}

#[tokio::test]
async fn titrage() {
    let base = base().await;
    let site = Site::start(&base, json!({})).await;
    let mut b = site.login("admin").await;
    b.open("/admin/diffusion?station=RADIO").await;
    b.submit(
        "Enregistrer le titrage",
        &[
            ("TitleSettings.Format", "{title} par {artist}"),
            ("TitleSettings.DefaultDisplay", "Radio <b>"),
        ],
    )
    .await;
    b.submit("Tout titrer", &[("TitleSettings.ResetOnOtherKinds", "true")]).await;
    b.submit("Musique seule", &[]).await;
    b.submit(
        "Enregistrer le titrage",
        &[
            ("TitleSettings.Kinds", "Music"),
            ("TitleSettings.Kinds", "Jingle"),
            ("TitleSettings.Kinds", "Command"),
            ("TitleSettings.Kinds", "News"),
            ("TitleSettings.Kinds", "faux"),
            ("TitleSettings.Kinds", "Ad"),
        ],
    )
    .await;
    b.submit(
        "Enregistrer le titrage",
        &[("!TitleSettings.Kinds", ""), ("TitleSettings.DefaultDisplay", "")],
    )
    .await;
    b.submit("Enregistrer le titrage", &[("TitleSettings.Format", "")]).await;
    b.submit("Enregistrer le titrage", &[("TitleSettings.Format", "{inconnu}")]).await;
    site.finish("titrage").await;
}

#[tokio::test]
async fn alertes() {
    let base = base().await;
    let site = Site::start(&base, json!({})).await;
    let mut b = site.login("admin").await;
    b.open("/admin/alertes").await;
    b.open("/admin/alertes/webhook").await;
    b.submit("Enregistrer", &[]).await;
    b.submit(
        "Enregistrer",
        &[("Input.Name", "Salon"), ("Input.Url", "https://exemple.test/webhook")],
    )
    .await;
    b.submit(
        "Envoyer un test",
        &[("Input.Name", "Salon"), ("Input.Url", "http://discord.com/api/webhooks/1/abc")],
    )
    .await;
    let hook = "https://discord.com/api/webhooks/112233445566778899/Jeton-secret_du_salon-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH";
    b.submit(
        "Enregistrer",
        &[
            ("Input.Name", "Salon <technique>"),
            ("Input.Url", hook),
            ("Input.Scope", "some"),
            ("!Input.Stations", ""),
            ("Input.MinSeverity", "Critical"),
        ],
    )
    .await;
    b.submit(
        "Enregistrer",
        &[
            ("Input.Name", "Salon <technique>"),
            ("Input.Url", hook),
            ("Input.Scope", "some"),
            ("Input.Stations", "RADIO"),
            ("Input.Stations", "AUTRE"),
            ("Input.Events", "silence"),
            ("Input.Events", "faux"),
            ("Input.GroupSeconds", "90"),
        ],
    )
    .await;
    b.open("/admin/alertes").await;
    b.open("/admin/alertes/webhook?id=1").await;
    b.submit("Enregistrer", &[("!Input.Events", "")]).await;
    b.submit("Enregistrer", &[("Input.GroupSeconds", "99999"), ("!Input.IsEnabled", "")])
        .await;
    b.submit(
        "Enregistrer",
        &[("Input.GroupSeconds", "120"), ("!Input.IsEnabled", ""), ("Input.Scope", "all")],
    )
    .await;
    b.open("/admin/alertes").await;
    b.open("/admin/alertes/webhook?id=99").await;
    b.open("/admin/alertes/webhook?id=1").await;
    b.submit("Supprimer", &[]).await;
    b.submit("Supprimer", &[("ConfirmDelete", "true")]).await;
    site.finish("alertes").await;
}

#[tokio::test]
async fn stockage_des_piges() {
    let base = base().await;
    let site = Site::start(&base, json!({})).await;
    let mut b = site.login("admin").await;
    b.open("/admin/piges/s3").await;
    b.submit("Enregistrer", &[]).await;
    b.submit("Tester", &[]).await;
    let fields = [
        ("Input.Endpoint", "https://s3.example.org"),
        ("Input.Region", "eu"),
        ("Input.Bucket", "Piges!"),
        ("Input.AccessKey", "cle"),
        ("Input.SecretKey", "tres-secret"),
        ("Input.Prefix", "<x>"),
    ];
    b.submit("Enregistrer", &fields).await;
    b.submit(
        "Enregistrer",
        &[
            ("Input.Bucket", "piges"),
            ("Input.SecretKey", "tres-secret"),
            ("Input.Prefix", "a/b"),
            ("Input.LocalKeepHours", "0"),
        ],
    )
    .await;
    b.submit(
        "Enregistrer",
        &[
            ("Input.Bucket", "piges"),
            ("Input.SecretKey", "tres-secret"),
            ("Input.LocalKeepHours", "72"),
            ("Input.MaxUploadMbps", "8"),
        ],
    )
    .await;
    b.submit("Enregistrer", &[("Input.Enabled", "true")]).await;
    b.submit("Retirer", &[]).await;
    b.submit("Retirer", &[("ConfirmRemove", "true")]).await;
    site.finish("stockage-des-piges").await;

    let base = TestDatabase::new().await;
    add_account(&base, account("admin", Some(PASSWORD), UserRole::Admin, &[])).await;
    let site = Site::start(&base, json!({ "noSecrets": true })).await;
    let mut b = site.login("admin").await;
    b.open("/admin/piges/s3").await;
    b.submit("Enregistrer", &fields).await;
    // Un serveur sans aucune station.
    for page in [
        "",
        "/stations",
        "/diffusion",
        "/diffusion/sortie",
        "/stereotool",
        "/piges",
        "/mediatheque",
        "/voicetracks",
        "/alertes/webhook",
    ] {
        b.open(&format!("/admin{page}")).await;
    }
    site.finish("sans-station").await;
}

#[tokio::test]
async fn journal() {
    let base = base().await;
    for (n, (action, details, ok)) in [
        ("station.create", "RADIO « <b> »", 1),
        ("station.update", "", 0),
        ("login", "poste & co", 1),
        ("output.save", "NULL", 1),
    ]
    .into_iter()
    .enumerate()
    {
        let insert = format!(
            "INSERT INTO `Audit` (`AtUtc`, `User`, `Action`, `StationId`, `Details`, `RemoteAddress`, `Success`) VALUES \
             ('2024-03-0{} 23:59:59.5', 'prog', '{action}', {}, '{details}', '192.0.2.{n}', {ok})",
            n + 1,
            ["1", "2", "99", "NULL"][n]
        );
        sql(&base.db, &insert).await;
    }
    let site = Site::start(&base, json!({})).await;
    let mut b = site.login("admin").await;
    b.open("/admin/journal").await;
    b.open("/admin/journal?du=2024-01-01&au=2024-03-03").await;
    b.submit("Filtrer", &[("compte", " PROG "), ("station", "1")]).await;
    b.submit(
        "Filtrer",
        &[("compte", ""), ("station", ""), ("action", "station."), ("issue", "refus")],
    )
    .await;
    b.submit("Filtrer", &[("action", "login"), ("issue", "ok"), ("nombre", "1000")])
        .await;
    b.open("/admin/journal?du=2024-05-01&au=2024-01-01&nombre=7&issue=x&station=abc&compte=%3Cb%3E")
        .await;
    b.open("/admin/journal?du=hier&au=2024-03-01").await;
    site.finish("journal").await;
}

#[tokio::test]
async fn mediatheque() {
    let base = base().await;
    let media = base.dir.join("audio");
    std::fs::create_dir_all(media.join("RADIO/musique")).unwrap();
    std::fs::write(media.join("RADIO/musique/un.wav"), wav(3)).unwrap();
    std::fs::write(media.join("RADIO/musique/faux.mp3"), "pas du son").unwrap();
    let site = Site::start(&base, json!({ "mediaRoot": media, "analyzer": true, "holdScan": true })).await;
    let mut b = site.login("admin").await;
    b.open("/admin/mediatheque?station=RADIO").await;
    b.submit("Créer la catégorie", &[]).await;
    b.submit(
        "Créer la catégorie",
        &[
            ("CategoryCode", "MUS"),
            ("CategoryName", "Musique <b>"),
            ("CategoryKind", "Music"),
            ("CategoryColor", "rouge"),
        ],
    )
    .await;
    b.submit(
        "Créer la catégorie",
        &[
            ("CategoryCode", "MUS"),
            ("CategoryName", "Musique <b>"),
            ("CategoryKind", "Music"),
            ("CategoryColor", "#112233"),
        ],
    )
    .await;
    b.submit(
        "Créer la catégorie",
        &[("CategoryCode", "JIN"), ("CategoryName", "Jingles"), ("CategoryKind", "Jingle")],
    )
    .await;
    b.submit("Ajouter la racine", &[("RootPath", "/etc")]).await;
    b.submit("Ajouter la racine", &[("RootPath", "RADIO/absent")]).await;
    let root = media.join("RADIO/musique");
    b.submit(
        "Ajouter la racine",
        &[("RootPath", root.to_str().unwrap()), ("RootCategory", "MUS"), ("RootKind", "Music")],
    )
    .await;
    b.submit("Ajouter la racine", &[("RootPath", root.to_str().unwrap())]).await;
    b.submit("Désactiver", &[]).await;
    b.submit("Activer", &[]).await;
    b.submit("Lancer un scan", &[]).await;
    b.open("/admin/mediatheque?station=RADIO").await;
    b.forge("/admin/mediatheque?station=RADIO&handler=Scan", &[]).await;
    // Arrete aussitot, ou l'instant d'apres : la page d'arrivee ne se compare pas.
    b.click("Arrêter le scan", &[]).await;
    b.wait_for("/admin/mediatheque?station=RADIO", "Lancer un scan").await;
    b.open("/admin/mediatheque?station=RADIO").await;
    site.release();
    // Ce scan-la peut finir avant que la page revienne.
    b.click("Lancer un scan", &[]).await;
    b.wait_for("/admin/mediatheque?station=RADIO", "Lancer un scan").await;
    b.open("/admin/mediatheque?station=RADIO").await;
    b.open("/admin/mediatheque?station=RADIO&categorie=1").await;
    b.submit("Enregistrer", &[("CategoryName", "Musiques"), ("CategoryColor", "")])
        .await;
    b.submit("Confirmer la suppression", &[]).await;
    b.submit("Confirmer le retrait", &[]).await;
    b.forge(
        "/admin/mediatheque?station=RADIO&handler=DeleteCategory",
        &[("CategoryId", "1"), ("ConfirmDelete", "true")],
    )
    .await;
    b.submit("Ajouter la racine", &[("RootPath", root.to_str().unwrap()), ("!RootRecursive", "")])
        .await;
    site.dump("`ScanRoots`", "`Recursive`, `IsEnabled`, `DefaultKind`").await;
    site.finish("mediatheque").await;
}

/// Un fichier WAV de quelques secondes : 440 Hz, 48 kHz, stereo.
fn wav(seconds: u32) -> Vec<u8> {
    let samples = (0..seconds * 48_000).flat_map(|n| {
        let value = (f64::from(n) * 440.0 / 48_000.0 * std::f64::consts::TAU).sin() * 12_000.0;
        [value as i16; 2]
    });
    let data: Vec<u8> = samples.flat_map(i16::to_le_bytes).collect();
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    out.extend(48_000_u32.to_le_bytes());
    out.extend(192_000_u32.to_le_bytes());
    out.extend(b"\x04\0\x10\0data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

#[tokio::test]
async fn double_authentification() {
    let base = base().await;
    let site = Site::start(&base, json!({ "totp": true, "clock": "2026-11-06T12:00:10Z" })).await;
    let mut b = site.browser("admin");
    b.open("/admin/login/enrolement").await;
    b.open("/admin/login/code").await;
    b.open("/admin/login?rd=%2Fadmin%2Fcomptes").await;
    b.submit("Se connecter", &[("Username", "admin"), ("Password", PASSWORD)]).await;
    b.ask("GET", "/admin/comptes").await;
    b.open("/admin/login/enrolement?rd=%2Fadmin%2Fcomptes").await;
    let key = b.key();
    b.submit("Valider et continuer", &[]).await;
    b.submit("Valider et continuer", &[("Code", "0000")]).await;
    b.submit("Valider et continuer", &[("Code", &site.code(&key, 5))]).await;
    assert_eq!(b.key(), key, "la meme cle apres une erreur");
    b.submit("Valider et continuer", &[("Code", &site.code(&key, 0))]).await;
    let recovery = b.recovery_codes();
    assert_eq!(recovery.len(), 10);
    b.ask("GET", "/admin/login/enrolement").await;
    b.open("/admin/comptes").await;
    b.open("/admin/mon-compte").await;
    site.advance(30);

    // Les connexions suivantes demandent un code, qui ne sert qu'une fois.
    let mut next = site.browser("admin");
    next.open("/admin/login?rd=https%3A%2F%2Failleurs.test%2Fpiege").await;
    next.submit("Se connecter", &[("Username", "admin"), ("Password", PASSWORD)]).await;
    next.ask("GET", "/admin").await;
    next.open("/admin/login/code").await;
    next.submit("Valider", &[]).await;
    next.submit("Valider", &[("Code", &site.code(&key, 5))]).await;
    let code = site.code(&key, 0);
    next.submit("Valider", &[("Code", &code)]).await;
    let mut other = site.browser("admin");
    other.open("/admin/login").await;
    other.submit("Se connecter", &[("Username", "admin"), ("Password", PASSWORD)]).await;
    other.submit("Valider", &[("Code", &code)]).await;
    other.submit("Valider", &[("Code", &recovery[0].to_lowercase())]).await;
    let mut other = site.browser("admin");
    other.open("/admin/login").await;
    other.submit("Se connecter", &[("Username", "admin"), ("Password", PASSWORD)]).await;
    other.submit("Valider", &[("Code", &recovery[0])]).await;
    // Cette etape a une fin.
    site.advance(600);
    other.submit("Valider", &[("Code", &site.code(&key, 0))]).await;

    // De nouveaux codes de secours remplacent les anciens.
    b.open("/admin/mon-compte").await;
    b.submit("Générer de nouveaux codes de secours", &[]).await;
    b.submit("Générer de nouveaux codes de secours", &[("TotpCode", &site.code(&key, 5))])
        .await;
    b.submit("Générer de nouveaux codes de secours", &[("TotpCode", &site.code(&key, 0))])
        .await;
    let fresh = b.recovery_codes();
    assert!(fresh.len() == 10 && !fresh.contains(&recovery[1]));
    b.open("/admin/mon-compte").await;
    let mut other = site.browser("admin");
    other.open("/admin/login").await;
    other.submit("Se connecter", &[("Username", "admin"), ("Password", PASSWORD)]).await;
    other.submit("Valider", &[("Code", &recovery[1])]).await;
    other.submit("Valider", &[("Code", &fresh[0])]).await;

    // Le telephone perdu d'un autre compte.
    let mut anim = site.browser("anim");
    anim.open("/admin/login").await;
    anim.submit("Se connecter", &[("Username", "anim"), ("Password", PASSWORD)]).await;
    anim.submit("Valider et continuer", &[("Code", &site.code(&anim.key(), 0))]).await;
    b.open("/admin/comptes").await;
    b.open("/admin/comptes/anim").await;
    b.submit("Réinitialiser le téléphone", &[]).await;
    b.submit("Réinitialiser le téléphone", &[("ConfirmTotpReset", "true")]).await;
    anim.open("/admin/mon-compte").await;
    let mut anim = site.browser("anim");
    anim.open("/admin/login").await;
    anim.submit("Se connecter", &[("Username", "anim"), ("Password", PASSWORD)]).await;

    // Trop d'echecs : le mot de passe est refuse aussi.
    let mut other = site.browser("admin");
    other.open("/admin/login").await;
    other.submit("Se connecter", &[("Username", "admin"), ("Password", PASSWORD)]).await;
    while other.click("Valider", &[("Code", &site.code(&key, 5))]).await.status == 200 {}
    other.open("/admin/login").await;
    other.submit("Se connecter", &[("Username", "admin"), ("Password", PASSWORD)]).await;
    site.finish("double-authentification").await;
}

#[tokio::test]
async fn double_authentification_sans_cle() {
    let base = base().await;
    let site = Site::start(&base, json!({ "totp": true, "noSecrets": true })).await;
    let mut b = site.browser("admin");
    b.open("/admin/login").await;
    let mut form = b.form("Se connecter", &[("Code", "123456")]);
    b.submit("Se connecter", &[("Username", "admin"), ("Password", PASSWORD)]).await;
    form.action = "/admin/login/enrolement".into();
    b.replay(&form).await;
    site.finish("double-authentification-sans-cle").await;
}

/// Un compte et ses navigateurs : ce qu'un changement ferme.
#[tokio::test]
async fn sessions() {
    let base = base().await;
    let site = Site::start(&base, json!({})).await;
    let mut admin = site.login("admin").await;
    let mut first = site.login("prog").await;
    let mut second = site.login("prog").await;
    first.open("/admin/mon-compte").await;
    let change = [("Current", PASSWORD), ("NewPassword", "motdepasse2"), ("Confirm", "motdepasse2")];
    first.submit("Changer le mot de passe", &change).await;
    first.open("/admin").await;
    second.open("/admin").await;
    // Un formulaire ouvert avant une autre connexion.
    let mut third = site.login("anim").await;
    third.open("/admin/mon-compte").await;
    let form = third.form("Changer le mot de passe", &change);
    let mut third = site.login("anim").await;
    third.replay(&form).await;
    // Compte desactive, puis supprime.
    admin.open("/admin/comptes/prog").await;
    admin.submit("Enregistrer", &[("!EnabledInput", "")]).await;
    first.open("/admin").await;
    let mut anim = site.login("anim").await;
    anim.open("/admin/alertes").await;
    // Droits changes : lus en base a chaque page.
    sql(
        &base.db,
        "UPDATE `Users` SET `Role` = 1, `IsSuperAdmin` = 0 WHERE `Username` = 'admin'",
    )
    .await;
    admin.open("/admin/comptes").await;
    admin.open("/admin").await;
    site.finish("sessions").await;
}

/// Des voix a enregistrer dans deux heures de demain, et le reste de la semaine sans programmation.
#[tokio::test]
async fn voice_tracks() {
    let base = base().await;
    sql(
        &base.db,
        "INSERT INTO `Categories` (`Id`, `StationId`, `Code`, `Name`, `Kind`, `SortOrder`) VALUES (1, 1, 'MUS', 'Musique', 0, 0)",
    )
    .await;
    let mut media = Vec::new();
    for n in 0..60 {
        media.push(MediaItem {
            station_id: 1,
            category_id: Some(1),
            file_path: format!("/m/{n:03}.flac"),
            file_path_hash: hash_path(&format!("/m/{n:03}.flac")),
            title: format!("Titre {n} <b>"),
            artist: if n % 5 == 0 { String::new() } else { format!("Artiste {n}") },
            duration_ms: 200_000,
            auto_cue_out_ms: Some(200_000),
            auto_segue_ms: Some(196_000),
            ..Default::default()
        });
    }
    base.db.context().add_range(&mut media).await.unwrap();
    let slot = |position, kind, label: Option<&str>, fill: Option<i32>, duration: Option<i32>| ClockSlotDto {
        id: 0,
        position,
        kind,
        label: label.map(Into::into),
        fill_until_ms: fill,
        duration_ms: duration,
        source: PickSourceDto {
            category_id: (kind == ClockSlotKind::Fill).then_some(1),
            ..Default::default()
        },
        ..Default::default()
    };
    let clock = ClockDto {
        station_id: 1,
        code: "VT".into(),
        name: "Horloge avec voix".into(),
        slots: vec![
            slot(0, ClockSlotKind::VoiceTrack, Some("Voix d'ouverture & <co>"), None, Some(75_000)),
            slot(1, ClockSlotKind::Fill, None, Some(1_800_000), None),
            slot(2, ClockSlotKind::VoiceTrack, None, None, None),
            slot(3, ClockSlotKind::Fill, None, None, None),
        ],
        ..Default::default()
    };
    let scheduling = SchedulingService::new(base.db.clone());
    let clock_id = scheduling.save_clock(&clock, None).await.unwrap().id;
    let cells: Vec<_> = (0..7 * 24)
        .map(|n| GridAssignmentDto {
            day_of_week: n / 24,
            hour: n % 24,
            clock_id,
            ..Default::default()
        })
        .collect();
    scheduling.set_grid(1, &cells).await.unwrap();
    let zone = find_time_zone(Some("Europe/Paris"));
    let tomorrow = DateTime::utc_now().in_zone(zone).naive().date() + Days::new(1);
    let from = DateTime::from(chrono::DateTime::<Utc>::from_naive_utc_and_offset(
        tomorrow.and_hms_opt(8, 0, 0).unwrap(),
        Utc,
    ));
    let options = GenerationOptions {
        seed: Some(5),
        ..Default::default()
    };
    scheduling.generate(1, from, from + TimeDelta::hours(2), &options).await.unwrap();

    let site = Site::start(&base, json!({})).await;
    let mut b = site.login("anim").await;
    b.open("/admin/voicetracks").await;
    b.open("/admin/voicetracks?station=RADIO").await;
    let mut b = site.login("prog").await;
    b.open("/admin/voicetracks?station=AUTRE").await;
    b.open("/admin/voicetracks?station=ABSENTE").await;
    site.finish("voice-tracks").await;
}

/// Le poste a installer : flux depose a la main, puis repris d'une source.
#[tokio::test]
async fn postes() {
    let base = base().await;
    let site = Site::start(&base, json!({})).await;
    let mut b = site.login("admin").await;
    b.open("/admin/postes").await;
    b.open("/admin/telecharger").await;
    b.forge("/admin/postes?handler=Check", &[]).await;
    site.finish("postes-sans-flux").await;

    let feed = base.dir.join("updates");
    std::fs::create_dir_all(&feed).unwrap();
    let site = Site::start(&base, json!({ "updates": feed })).await;
    let mut b = site.login("admin").await;
    b.open("/admin/postes").await;
    b.open("/admin/telecharger").await;
    publish(&feed, "win", "RadioPlayoutPoste-win-Setup.exe", "0.4.100");
    publish(&feed, "osx-arm64", "Radio Playout <Poste>.pkg", "0.4.101");
    b.open("/admin/postes").await;
    let mut b = site.login("visiteur").await;
    b.open("/admin/telecharger").await;
    b.open("/admin/postes").await;
    site.finish("postes").await;
}

/// Une version du poste dans un dossier, comme la source la publie.
fn publish(folder: &Path, channel: &str, setup: &str, version: &str) {
    let content = format!("installateur {version}");
    let hash = ring::digest::digest(&ring::digest::SHA256, content.as_bytes());
    let hash: String = hash.as_ref().iter().map(|b| format!("{b:02X}")).collect();
    let manifest = json!({
        "channel": channel, "version": version, "commit": "abc1234", "contractMajor": 1, "contractMinor": 19,
        "files": [{ "name": setup, "size": content.len(), "sha256": hash }],
    });
    std::fs::write(folder.join(setup), content).unwrap();
    std::fs::write(folder.join(format!("poste.{channel}.json")), manifest.to_string()).unwrap();
}

/// Rien a jouer : le silence se voit au bout de quelques secondes, puis plus rien ne change.
async fn settled(b: &mut Browser<'_>) {
    b.wait_for("/admin?station=RADIO", "Silence : silence depuis").await;
    b.wait_for("/admin?station=RADIO", "Silence à l'antenne depuis").await;
    b.wait_for("/admin?station=RADIO", "aucun élément de secours disponible").await;
}

/// Une station vraiment a l'antenne, sans encodeurs ni logger.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn antenne_sans_encodeurs() {
    let base = base().await;
    let site = Site::start(&base, json!({ "hosted": ["RADIO"] })).await;
    let mut b = site.login("admin").await;
    settled(&mut b).await;
    for page in [
        "/admin?station=RADIO",
        "/admin/diffusion?station=RADIO",
        "/admin/piges?station=RADIO",
        "/admin/stereotool?station=RADIO",
        "/admin/stations",
    ] {
        b.open(page).await;
    }
    b.forge("/admin/stereotool?station=RADIO&handler=Bypass", &[("Value", "true")])
        .await;
    b.forge("/admin/stereotool?station=RADIO&handler=OpenUi", &[]).await;
    site.finish("antenne-sans-encodeurs").await;
}

/// La meme avec ses sorties, son logger et Stereo Tool, remplace par un programme qui rend ce qu'il recoit.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn antenne() {
    let base = base().await;
    let tool = base.dir.write("faux-stereo-tool", "#!/bin/sh\nexec cat\n");
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let settings = ServerSettingsStore::new(&base.db);
    settings
        .set(&ServerSettingsStore::stereo_tool_command_key("RADIO"), tool.to_str().unwrap())
        .await
        .unwrap();
    settings
        .set(&ServerSettingsStore::stereo_tool_web_port_key("RADIO"), "0")
        .await
        .unwrap();
    let site = Site::start(
        &base,
        json!({ "hosted": ["RADIO"], "encoders": true, "logger": true, "stereoToolUi": "https://traitement.example.org/ui" }),
    )
    .await;
    let mut b = site.login("admin").await;
    b.wait_for("/admin/piges?station=RADIO", "ENREGISTRE ").await;
    settled(&mut b).await;

    b.open("/admin/piges?station=RADIO").await;
    b.submit("Enregistrer", &[("BitrateKbps", "77")]).await;
    b.submit("Enregistrer", &[("RetentionDays", "0")]).await;
    b.submit("Enregistrer", &[("RetentionDays", "abc")]).await;
    b.submit("Enregistrer", &[("BitrateKbps", "192"), ("RetentionDays", "45")]).await;

    b.open("/admin/stereotool?station=RADIO").await;
    b.submit("Enregistrer la licence", &[("LicenceKey", "")]).await;
    b.submit("Enregistrer la licence", &[("LicenceKey", "court")]).await;
    b.submit("Enregistrer la licence", &[("LicenceKey", "<ABCD-EFGH-IJKL-4321>")]).await;
    b.submit("Retirer la licence", &[]).await;
    b.forge("/admin/stereotool?station=RADIO&handler=ClearLicence", &[]).await;
    for value in ["", "abc", "-4,5", "3.5", "99", "0"] {
        b.submit("Appliquer", &[("Reduction", value)]).await;
        if value == "99" {
            b.wait_for("/admin/stereotool?station=RADIO", "réduit de 24 dB").await;
        }
    }
    b.wait_for("/admin/stereotool?station=RADIO", "prennent le son du bus tel quel")
        .await;
    b.open("/admin/stereotool?station=RADIO&handler=Download").await;
    b.upload("Envoyer et activer", "StsFile", "", b"").await;
    b.upload("Envoyer et activer", "StsFile", "vide.sts", b"").await;
    b.upload("Envoyer et activer", "StsFile", "C:\\presets\\son.txt", b"pas un preset")
        .await;
    b.upload(
        "Envoyer et activer",
        "StsFile",
        "C:\\presets\\Ma <radio>.sts",
        b"[Stereo Tool]\nPreset=un\n",
    )
    .await;
    b.upload("Envoyer et activer", "StsFile", "deux.sts", b"[Stereo Tool]\nPreset=deux\n")
        .await;
    b.ask("GET", "/admin/stereotool?station=RADIO&handler=Download").await;
    b.submit("Réactiver", &[]).await;
    b.forge("/admin/stereotool?station=RADIO&handler=Activate", &[("StsName", "../absent.sts")])
        .await;
    b.forge("/admin/stereotool?station=RADIO&handler=Bypass", &[("Value", "true")])
        .await;
    b.forge("/admin/stereotool?station=RADIO&handler=Bypass", &[("Value", "false")])
        .await;
    b.click("Ouvrir l'interface", &[]).await;

    let mut limited = site.login("prog").await;
    limited.open("/admin/stereotool?station=RADIO").await;
    limited.open("/admin/piges?station=RADIO").await;
    let mut visitor = site.login("visiteur").await;
    visitor.open("/admin?station=RADIO").await;

    b.click("Activer le traitement", &[]).await;
    b.wait_for("/admin/stereotool?station=RADIO", "EN MARCHE").await;
    site.finish("antenne").await;
}

/// Le bouton « Envoyer un test », contre un faux Discord : ce qui part, et ce que la page en dit.
#[tokio::test]
async fn essai_d_alerte() {
    let answers = [204, 204, 404, 429, 500];
    let received = Arc::new(Mutex::new(Vec::new()));
    let kept = received.clone();
    let discord = HttpServer::start(Arc::new(move |request: Request| {
        let mut all = kept.lock().unwrap();
        all.push(format!("{} {}", request.path, request.text()));
        let answer = Response::status(answers[all.len() - 1]);
        let answer = if all.len() == 4 { answer.with("Retry-After", "12") } else { answer };
        // La page ne dit pas une duree nulle.
        Reply::Later(Duration::from_millis(20), answer)
    }))
    .await;
    let base = base().await;
    let site = Site::start(&base, json!({ "discord": discord.port })).await;
    let mut b = site.login("admin").await;
    let token = "Jeton-secret_du_salon-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH";
    let hook = format!("https://discord.com/api/webhooks/112233445566778899/{token}");
    let typed = [
        ("Input.Name", "Salon <technique>"),
        ("Input.Url", hook.as_str()),
        ("Input.Events", "silence"),
    ];
    b.open("/admin/alertes/webhook").await;
    b.submit("Envoyer un test", &typed).await;
    b.submit("Enregistrer", &typed).await;
    b.open("/admin/alertes").await;
    for _ in 0..3 {
        b.submit("Envoyer un test", &[]).await;
    }
    b.open("/admin/alertes/webhook?id=1").await;
    b.submit("Envoyer un test", &[]).await;
    b.forge("/admin/alertes?handler=Test", &[("Id", "99")]).await;
    b.open("/admin/journal").await;
    site.dump(
        "`AlertWebhooks`",
        "`Name`, `Url`, `Stations`, `Events`, `MinSeverity`, `GroupSeconds`, `IsEnabled`",
    )
    .await;
    let received = std::mem::take(&mut *received.lock().unwrap());
    assert_eq!(received.len(), 5);
    let own = |r: &String| {
        r.starts_with(&format!("/api/webhooks/112233445566778899/{token} ")) && r.contains("Test d'alerte") && r.contains("\"parse\":[]")
    };
    assert!(received.iter().all(own), "{received:#?}");
    site.finish("essai-d-alerte").await;
}

/// Le bouton « Tester » du stockage des piges, contre un faux service S3 : essai reussi, puis chaque refus.
#[tokio::test]
async fn essai_du_stockage() {
    let s3 = FakeS3::start().await;
    let endpoint = s3.endpoint();
    let base = base().await;
    let site = Site::start(&base, json!({})).await;
    let mut b = site.login("admin").await;
    b.open("/admin/piges/s3").await;
    let typed = [
        ("Input.Endpoint", endpoint.as_str()),
        ("Input.Region", "test-region-1"),
        ("Input.Bucket", fake_s3::BUCKET),
        ("Input.Prefix", "piges"),
        ("Input.AccessKey", fake_s3::ACCESS_KEY),
        ("Input.SecretKey", fake_s3::SECRET_KEY),
        ("Input.PathStyle", "true"),
    ];
    b.submit("Tester", &typed).await;
    assert!(s3.state().objects.is_empty(), "l'objet d'essai est efface");
    b.submit("Enregistrer", &typed).await;
    // Champ vide : la cle enregistree.
    b.submit("Tester", &[]).await;
    for (verb, status, code) in [
        ("PUT", 403, "AccessDenied"),
        ("PUT", 403, "InvalidAccessKeyId"),
        ("PUT", 403, "SignatureDoesNotMatch"),
        ("PUT", 404, "NoSuchBucket"),
        ("PUT", 501, "NotImplemented"),
        ("GET", 403, "AccessDenied"),
        ("LIST", 403, "AccessDenied"),
        ("DELETE", 403, "AccessDenied"),
    ] {
        s3.state().refuse = [(verb, (status, code))].into();
        b.submit("Tester", &[]).await;
    }
    b.submit(
        "Tester",
        &[("Input.Endpoint", "http://127.0.0.1:1"), ("Input.SecretKey", fake_s3::SECRET_KEY)],
    )
    .await;
    b.submit("Enregistrer", &[("Input.SecretKey", "autre-cle-secrete-0123456789")])
        .await;
    b.open("/admin/journal").await;
    let stored = base
        .db
        .context()
        .rows(
            &format!(
                "SELECT `Value` AS `Line` FROM `ServerSettings` WHERE `Key` = '{}'",
                AircheckS3SettingsStore::SETTING_KEY
            ),
            &params![],
        )
        .await;
    let Line(stored) = stored.unwrap().pop().unwrap();
    assert!(stored.contains("v1.") && !stored.contains("autre-cle-secrete"));
    site.finish("essai-du-stockage").await;
}

/// Une administration remplie, laissee a un vrai navigateur (`rust/tools/admin-captures.py`) : le port va dans le fichier `RADIO_ADMIN_OPEN`, l'effacer
/// arrete le serveur.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attend un navigateur"]
async fn ouverte() {
    let file = std::path::PathBuf::from(std::env::var_os("RADIO_ADMIN_OPEN").expect("RADIO_ADMIN_OPEN"));
    let base = base().await;
    let media = base.dir.join("audio");
    std::fs::create_dir_all(media.join("RADIO/musique")).unwrap();
    std::fs::write(media.join("RADIO/musique/un.wav"), wav(3)).unwrap();
    for (n, action) in ["station.create", "output.save", "login"].into_iter().enumerate() {
        let insert = format!(
            "INSERT INTO `Audit` (`AtUtc`, `User`, `Action`, `StationId`, `Details`, `RemoteAddress`, `Success`) VALUES \
             ('2024-03-0{} 12:00:00', 'prog', '{action}', 1, 'Détail n° {n}', '192.0.2.{n}', {})",
            n + 1,
            n % 2
        );
        sql(&base.db, &insert).await;
    }
    let site = Site::start(
        &base,
        json!({ "mediaRoot": media, "icecast": "https://flux.example.org", "hosted": ["RADIO"], "encoders": true, "logger": true }),
    )
    .await;
    let mut b = site.login("admin").await;
    b.open("/admin/diffusion/sortie?station=RADIO").await;
    // Un port ou rien n'ecoute : la sortie essaie sans fin, avec la meme erreur.
    let output = OUTPUT.map(|(name, value)| match name {
        "Input.Host" => (name, "127.0.0.1"),
        "Input.Port" => (name, "1"),
        _ => (name, value),
    });
    b.submit("Enregistrer", &output).await;
    b.open("/admin/alertes/webhook").await;
    let hook = "https://discord.com/api/webhooks/112233445566778899/Jeton-secret_du_salon-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH";
    b.submit("Enregistrer", &[("Input.Name", "Salon technique"), ("Input.Url", hook)])
        .await;
    b.open("/admin/mediatheque?station=RADIO").await;
    b.submit(
        "Créer la catégorie",
        &[
            ("CategoryCode", "MUS"),
            ("CategoryName", "Musique"),
            ("CategoryKind", "Music"),
            ("CategoryColor", "#c04030"),
        ],
    )
    .await;
    b.submit(
        "Ajouter la racine",
        &[("RootPath", media.join("RADIO/musique").to_str().unwrap()), ("RootCategory", "MUS")],
    )
    .await;
    b.open("/admin/piges/s3").await;
    b.submit(
        "Enregistrer",
        &[
            ("Input.Endpoint", "https://s3.example.org"),
            ("Input.Bucket", "piges"),
            ("Input.AccessKey", "cle"),
            ("Input.SecretKey", "tres-secret"),
        ],
    )
    .await;
    b.wait_for("/admin/piges?station=RADIO", "ENREGISTRE ").await;
    settled(&mut b).await;
    b.wait_for("/admin/diffusion?station=RADIO", "RECONNEXION").await;
    // Rien ne s'ajoute plus aux alertes entre deux captures.
    sql(&base.db, "DELETE FROM `Incidents`").await;
    incidents(&base).await;
    sql(
        &base.db,
        "CREATE TRIGGER `Fige` AFTER INSERT ON `Incidents` BEGIN DELETE FROM `Incidents` WHERE `Id` = NEW.`Id`; END",
    )
    .await;
    std::fs::write(&file, site.port.to_string()).unwrap();
    while file.exists() {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
