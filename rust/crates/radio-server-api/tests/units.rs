//! Fonctions pures : `tests/golden/units.json` porte les arguments et les resultats du C# (`rust/tools/reference-server-api`).

mod common;

use std::collections::HashMap;
use std::fmt::Display;

use chrono::TimeDelta;
use radio_contracts::{AccountAccess, DateTime, PermissionRuleDto, json, permission_catalog};
use radio_server_api::admin::{AdminTheme, permission_form, safe_return};
use radio_server_api::metrics::PrometheusExposition;
use radio_server_api::oidc::{OidcOptions, local_part};
use radio_server_api::security::totp::{self, recovery_codes};
use radio_server_api::security::{LoginThrottle, SessionService, TotpService, UserService, forbidden_grants};
use ring::digest::{SHA256, digest};
use serde_json::{Value, json};

fn units() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/units.json");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// Joue tous les cas d'une fonction ; le dernier element d'un cas (ou les `results` derniers) est le resultat attendu.
fn check(function: &str, results: usize, ours: impl Fn(&[Value]) -> Value) {
    let all = units();
    let cases = all[function].as_array().unwrap_or_else(|| panic!("{function} absente"));
    let mut wrong = Vec::new();
    for case in cases {
        let (arguments, expected) = case.as_array().unwrap().split_at(case.as_array().unwrap().len() - results);
        let expected = if results == 1 { expected[0].clone() } else { expected.into() };
        let ours = ours(arguments);
        if ours != expected {
            wrong.push(format!("{function}({arguments:?})\n  C#   {expected}\n  Rust {ours}"));
        }
    }
    assert!(wrong.is_empty(), "{} ecarts sur {}\n{}", wrong.len(), cases.len(), wrong.join("\n"));
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02X}")).collect()
}

fn outcome(result: Result<Value, impl Display>) -> Value {
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error.to_string() }),
    }
}

/// Secondes entieres sans virgule, comme le JSON du C#.
fn number(value: f64) -> Value {
    if value.fract() == 0.0 { json!(value as i64) } else { json!(value) }
}

fn span(value: &Value) -> TimeDelta {
    TimeDelta::milliseconds((value.as_f64().unwrap() * 1000.0) as i64)
}

fn rules(value: &Value) -> Vec<PermissionRuleDto> {
    json::WEB.from_str(&value.to_string()).unwrap()
}

fn access(value: &Value) -> AccountAccess {
    AccountAccess::new(true, value["super"].as_bool().unwrap(), rules(&value["rules"]))
}

fn as_json(rules: &[PermissionRuleDto]) -> Value {
    serde_json::from_str(&json::WEB.to_string(rules).unwrap()).unwrap()
}

#[test]
fn password_hashes() {
    check("password_verify", 1, |a| {
        let ours = UserService::verify(text(&a[0]), text(&a[1]));
        if text(&a[1]) == "pbkdf2$sha256$210000$$" {
            assert!(!ours, "le C# accepte tout mot de passe pour une empreinte vide");
            return json!(true);
        }
        json!(ours)
    });
}

/// Texte lu par un lecteur de QR code dans les lignes, avec leur marge blanche.
fn scanned(rows: &Value) -> String {
    let rows: Vec<&[u8]> = rows.as_array().unwrap().iter().map(|row| text(row).as_bytes()).collect();
    let (scale, margin) = (4, 4);
    let size = (rows.len() + 2 * margin) * scale;
    let dark = |at: usize| (at / scale).checked_sub(margin);
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(size, size, |x, y| {
        let module = dark(y).and_then(|y| rows.get(y)?.get(dark(x)?));
        if module == Some(&b'1') { 0 } else { 255 }
    });
    image.detect_grids()[0].decode().unwrap().1
}

#[test]
fn codes_and_keys() {
    check("totp_code", 1, |a| {
        let secret = totp::from_base32(text(&a[0])).unwrap();
        json!(totp::code_of(&secret, a[1].as_i64().unwrap(), a[2].as_u64().unwrap() as usize))
    });
    check("base32", 3, |a| {
        let bytes: Vec<u8> = text(&a[0])
            .as_bytes()
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        let encoded = totp::to_base32(&bytes);
        json!([encoded, hex(totp::from_base32(&encoded).unwrap()), totp::group_key(&encoded)])
    });
    check("from_base32", 1, |a| {
        outcome(totp::from_base32(text(&a[0])).map(|b| json!(hex(b))).ok_or("FormatException"))
    });
    check("totp_match", 1, |a| {
        let secret = totp::from_base32(text(&a[0])).unwrap();
        let at = chrono::DateTime::from_timestamp(a[2].as_i64().unwrap(), 0).unwrap();
        json!(totp::match_step(&secret, text(&a[1]), DateTime::from(at)))
    });
    check("otp_auth_uri", 1, |a| json!(totp::otp_auth_uri(text(&a[0]), text(&a[1]))));
    // Meme texte et meme taille ; le decoupage et le masque choisis different du C#, et un lecteur de QR code les ignore.
    check("qr_rows", 1, |a| {
        let ours = json!(totp::qr_rows(text(&a[0])));
        let cases = units();
        let golden = &cases["qr_rows"].as_array().unwrap().iter().find(|case| case[0] == a[0]).unwrap()[1];
        assert_eq!(ours.as_array().unwrap().len(), golden.as_array().unwrap().len());
        assert_eq!((scanned(&ours), scanned(golden)), (text(&a[0]).to_owned(), text(&a[0]).to_owned()));
        golden.clone()
    });
    check("recovery", 3, |a| {
        let normalized = recovery_codes::normalize(text(&a[0]));
        let hash = recovery_codes::hash(a[1].as_i64().unwrap() as i32, &normalized);
        json!([normalized, recovery_codes::looks_like_recovery_code(&normalized), hash])
    });
}

#[test]
fn settings_and_durations() {
    check("parse_duration", 1, |a| {
        let (default, min, max) = (
            SessionService::DEFAULT_REVERIFY,
            SessionService::MIN_REVERIFY,
            SessionService::MAX_REVERIFY,
        );
        let parsed = SessionService::parse_duration(a[0].as_str(), default, min, max, "RADIO_TOTP_REVERIFY");
        if a[0] == "2147483647d" {
            assert!(parsed.is_err(), "le C# echoue sur un depassement, sans phrase utile");
            return json!({ "error": "OverflowException" });
        }
        outcome(parsed.map(|d| json!(d.map(|d| d.num_seconds()))))
    });
    check("describe_duration", 1, |a| json!(SessionService::describe(span(&a[0]))));
    check("describe_wait", 1, |a| json!(LoginThrottle::describe(span(&a[0]))));
    check("totp_required", 1, |a| {
        outcome(TotpService::parse_required(a[0].as_str()).map(|r| json!(r)))
    });
    check("client_understands", 1, |a| json!(TotpService::client_understands(a[0].as_str())));
}

#[test]
fn return_paths_never_leave_the_server() {
    check("safe_return", 1, |a| json!(safe_return(a[0].as_str(), "radio.test")));
    check("theme_return", 1, |a| json!(AdminTheme::safe_return(a[0].as_str())));
}

#[test]
fn declared_applications() {
    check("local_part", 1, |a| json!(local_part(text(&a[0]), a[1].as_i64().unwrap() as i32)));
    check("oidc_configuration", 1, |a| {
        let Some(o) = OidcOptions::from_configuration(|name| a[0][name].as_str().map(str::to_owned)) else {
            return Value::Null;
        };
        let client = |c: &radio_server_api::oidc::OidcClient| {
            json!({ "id": c.id, "redirectUri": c.redirect_uri, "secretFile": c.secret_file,
                "minRole": c.legacy_min_role.map(|r| r.to_string()), "label": c.label, "url": c.url })
        };
        json!({ "issuer": o.issuer, "emailDomain": o.email_domain, "minutes": number(o.access_token_lifetime.num_seconds() as f64 / 60.0),
            "plainBackchannel": o.plain_backchannel, "clients": o.clients.iter().map(client).collect::<Vec<_>>() })
    });
}

#[test]
fn permission_forms() {
    let catalog = permission_catalog::with_applications(&[("wiki", "Wiki"), ("outil", "Outil")]);
    let stations = [("DEMO", "Démo"), ("NORD", "Nord")].map(|(code, name)| (code.to_owned(), name.to_owned()));
    check("permission_form", 2, |a| {
        let blocks = permission_form::build(&rules(&a[0]), &catalog, &stations, &access(&a[1]));
        let flag = |b: bool| if b { "True" } else { "False" };
        let mut lines = Vec::new();
        let mut summary = Vec::new();
        for b in &blocks {
            let quick: Vec<String> = b.categories.iter().map(|c| format!("{}:{}", c.quick, c.granted_count)).collect();
            summary.push(quick.join(" "));
            for c in &b.categories {
                let (station, name) = (
                    b.station.as_deref().unwrap_or_default(),
                    b.station_name.as_deref().unwrap_or_default(),
                );
                let (rules, all) = (flag(b.has_rules), flag(c.can_choose_all));
                lines.push(format!(
                    "{}|{station}|{name}|{rules}|{}|{}|{all}|{}",
                    b.scope, c.field_name, c.quick, c.granted_count
                ));
                lines.extend(c.rows.iter().map(|r| format!("{}|{}|{}", r.field_name, r.state, flag(r.can_allow))));
            }
        }
        json!([summary, hex(digest(&SHA256, lines.join("\n").as_bytes()))])
    });
    check("permission_parse", 1, |a| {
        let form: HashMap<&str, &str> = a[1].as_object().unwrap().iter().map(|(k, v)| (k.as_str(), text(v))).collect();
        as_json(&permission_form::parse(
            |name| form.get(name).copied(),
            &rules(&a[0]),
            &catalog,
            &stations,
        ))
    });
    check("forbidden_grants", 1, |a| {
        let before = AccountAccess::new(true, false, rules(&a[1]));
        let after = AccountAccess::new(true, false, rules(&a[2]));
        json!(forbidden_grants(&access(&a[0]), &before, &after, &["DEMO", "NORD"]))
    });
}

#[test]
fn metrics_text() {
    check("prometheus", 1, |_| {
        let values = [
            (0.0, "0"),
            (-0.0, "-0"),
            (1.0, "1"),
            (-1.5, "-1.5"),
            (0.1, "0.1"),
            (1e21, "1E+21"),
            (1e-7, "1E-07"),
            (123_456_789.125, "123456789.125"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "Infinity"),
            (f64::NEG_INFINITY, "-Infinity"),
            (1.0 / 3.0, "0.3333333333333333"),
            (1e15, "1000000000000000"),
            (1e16, "10000000000000000"),
            (5e-324, "5E-324"),
            (f64::MAX, "1.7976931348623157E+308"),
        ];
        let mut e = PrometheusExposition::default();
        for (value, name) in values {
            e.gauge("valeur", "Une valeur.\nSur deux lignes \\ fin", value, &[("texte", name)]);
        }
        e.counter("compteur_total", "Un compteur", 3.0, &[]);
        e.counter("compteur_total", "Un compteur", 4.0, &[]);
        e.counter(
            "compteur_total",
            "Un compteur",
            5.0,
            &[("a", "guillemet \" barre \\ ligne\nfin"), ("b", "é")],
        );
        e.gauge("valeur", "ignorée", 7.0, &[("texte", "x")]);
        json!(e.render())
    });
}
