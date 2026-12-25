//! Adresses de webhook : seules les adresses officielles de Discord passent, le jeton ne se lit jamais.

use radio_server_core::alerts::{AlertRule, DiscordWebhookUrl, alert_events};
use radio_server_data::{AlertSeverity, AlertWebhookRow};

const PATH: &str = "/api/webhooks/112233445566778899/jeton-secret_DE-TEST-0123456789";

fn parse(text: &str) -> Option<DiscordWebhookUrl> {
    DiscordWebhookUrl::parse(Some(text))
}

#[test]
fn official_hosts_are_accepted() {
    for host in [
        "discord.com",
        "discordapp.com",
        "ptb.discord.com",
        "canary.discord.com",
        "ptb.discordapp.com",
        "canary.discordapp.com",
    ] {
        let url = format!("https://{host}{PATH}");
        assert_eq!(parse(&url).unwrap().secret(), url);
    }
}

#[test]
fn the_canonical_form_ignores_case_of_host_spaces_and_final_slash() {
    let url = parse(&format!("  HTTPS://Discord.COM{PATH}/ \n")).unwrap();
    assert_eq!(url.secret(), format!("https://discord.com{PATH}"));
}

#[test]
fn anything_else_is_refused() {
    assert!(DiscordWebhookUrl::parse(None).is_none());
    // Avec un chemin valide : le reste seul est en cause.
    for before in [
        "discord.com",
        // Pas de https
        "http://discord.com",
        "ftp://discord.com",
        "//discord.com",
        // Adresses internes
        "https://127.0.0.1",
        "https://localhost",
        "https://[::1]",
        "https://10.0.0.5",
        "https://192.168.1.1",
        "https://radio-mariadb:3306",
        // Autres hotes, ressemblances
        "https://example.org",
        "https://discord.com.example.org",
        "https://example-discord.com",
        "https://notdiscord.com",
        "https://www.discord.com",
        "https://discord.gg",
        "https://ptb.canary.discord.com",
        "https://discord.com.",
        "https://d\u{456}scord.com", // « i » cyrillique
        "https://xn--dscord-3ve.com",
        // Identifiants, port, autre hote cache derriere un arobase ou une barre oblique inverse
        "https://discord.com@example.org",
        "https://user:pass@discord.com",
        "https://example.org#@discord.com",
        "https://example.org\\@discord.com",
        "https:\\\\discord.com",
        "https://discord.com:443",
        "https://discord.com:8443",
    ] {
        assert!(parse(&format!("{before}{PATH}")).is_none(), "{before}");
    }
    // Autre chemin, traversee, requete, fragment
    for text in [
        "",
        "   ",
        "https://169.254.169.254/latest/meta-data/",
        "https://discord.com/",
        "https://discord.com/api/webhooks/",
        "https://discord.com/api/webhooks/112233445566778899",
        "https://discord.com/api/v10/webhooks/112233445566778899/jeton-secret_DE-TEST-0123456789",
        "https://discord.com/webhooks/112233445566778899/jeton-secret_DE-TEST-0123456789",
        "https://discord.com/api/webhooks/../../../etc/passwd",
        "https://discord.com/api/webhooks/112233445566778899/../../users/@me",
        "https://discord.com/api/webhooks/abcdef/jeton-secret_DE-TEST-0123456789",
        "https://discord.com/api/webhooks/112233445566778899/court",
        "https://discord.com/api/webhooks/112233445566778899/jeton%2F..%2F..%2Fsecret",
    ] {
        assert!(parse(text).is_none(), "{text}");
    }
    for after in ["/slack", "/github", "?wait=true", "#fragment", "\r\nHost: example.org"] {
        assert!(parse(&format!("https://discord.com{PATH}{after}")).is_none(), "{after}");
    }
}

#[test]
fn an_oversized_address_is_refused() {
    assert!(parse(&format!("https://discord.com/api/webhooks/1234567/{}", "a".repeat(600))).is_none());
}

#[test]
fn the_masked_form_never_shows_the_token_even_by_accident() {
    let url = parse(&format!("https://discord.com{PATH}")).unwrap();
    assert_eq!(url.masked(), "https://discord.com/api/webhooks/…8899/••••••");
    assert_eq!(url.to_string(), url.masked());
    assert!(!format!("{url:?}").contains("jeton"));
}

#[test]
fn an_invalid_stored_address_is_never_copied_back() {
    assert_eq!(
        DiscordWebhookUrl::mask(Some("http://adresse-interne:8080/secret")),
        "adresse non valide"
    );
}

#[test]
fn the_catalog_has_unique_stable_keys_and_every_episode_says_how_it_ends() {
    let all = alert_events::all();
    let mut keys: Vec<_> = all.iter().map(|e| e.key).collect();
    assert!(keys.iter().all(|k| k.chars().all(|c| c.is_ascii_lowercase() || c == '-')));
    for key in [
        "silence",
        "station-panne",
        "station-arret",
        "sortie",
        "traitement",
        "fichier",
        "generation",
        "horizon",
        "demarrage",
    ] {
        assert!(keys.contains(&key), "{key}");
    }
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), all.len());
    assert!(all.iter().all(|e| !e.label.is_empty() && !e.help.is_empty()));
    assert!(std::ptr::eq(
        alert_events::find(Some("silence")).unwrap(),
        &raw const alert_events::SILENCE
    ));
    assert!(alert_events::find(Some("inconnu")).is_none());
    assert!(alert_events::SILENCE.has_end());
    assert!(!alert_events::UNREADABLE_FILE.has_end());
}

#[test]
fn a_webhook_filters_by_station_event_and_severity() {
    let rule = |stations: &str, events: &[&str], min_severity| {
        AlertRule::from_row(&AlertWebhookRow {
            stations: stations.into(),
            events: alert_events::to_stored(events),
            min_severity,
            group_seconds: 300,
            ..Default::default()
        })
    };
    let chosen = ["silence", "fichier"];
    let r = rule("RADIO", &chosen, AlertSeverity::Critical);
    assert!(r.matches(&alert_events::SILENCE, Some("RADIO")));
    assert!(
        r.matches(&alert_events::SILENCE, Some("radio")),
        "casse ignoree, comme partout pour les codes"
    );
    assert!(!r.matches(&alert_events::SILENCE, Some("AUTRE")), "autre station");
    assert!(
        !r.matches(&alert_events::OUTPUT_DOWN, Some("RADIO")),
        "evenement non coche, meme critique"
    );
    assert!(
        !r.matches(&alert_events::UNREADABLE_FILE, Some("RADIO")),
        "coche mais sous la gravite minimale"
    );

    let all = rule("", &chosen, AlertSeverity::Info);
    assert!(
        all.matches(&alert_events::UNREADABLE_FILE, Some("NIMPORTE")),
        "aucune station cochee = toutes"
    );

    let server = rule("RADIO", &["demarrage"], AlertSeverity::Info);
    assert!(
        server.matches(&alert_events::SERVER_STARTED, None),
        "un evenement de tout le serveur passe le filtre de stations"
    );
    assert!(
        !server.matches(&alert_events::SERVER_STARTED, Some("AUTRE")),
        "en mode une station il appartient a la station"
    );
}
