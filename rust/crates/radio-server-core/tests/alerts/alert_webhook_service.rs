//! Webhooks d'alerte en base : saisies refusees, adresse gardee, jamais montree (la partie sans page web de `AlertesAdminPageTests`).

use radio_server_core::alerts::{AlertWebhookInput, AlertWebhookService};
use radio_server_data::{AlertSeverity, AlertWebhookRow, params};

use crate::common::{TestDatabase, invalid};
use crate::fake_discord::{TOKEN, url};

const ID: &str = "112233445566778899";

fn form() -> AlertWebhookInput {
    AlertWebhookInput {
        name: "Salon technique".into(),
        url: Some(url(ID)),
        is_enabled: true,
        stations: Vec::new(),
        events: vec!["silence".into(), "sortie".into()],
        min_severity: AlertSeverity::Info,
        group_seconds: 300,
    }
}

#[tokio::test]
async fn an_address_is_stored_once_then_kept_and_never_shown() {
    let base = TestDatabase::new().await;
    let service = AlertWebhookService::new(&base.db);
    let input = AlertWebhookInput {
        stations: vec![" demo ".into(), "DEMO".into(), "Autre".into(), String::new()],
        min_severity: AlertSeverity::Critical,
        group_seconds: 120,
        ..form()
    };
    let (view, changed) = service.save(0, &input).await.unwrap();
    assert!(changed);
    assert_eq!(view.masked_url, "https://discord.com/api/webhooks/…8899/••••••");
    assert_eq!(view.stations, ["demo", "Autre"]);
    let audit = AlertWebhookService::audit_text(&view, changed, true);
    assert_eq!(
        audit,
        "Salon technique : actif, stations demo,Autre, événements silence,sortie, gravité minimale Critique, regroupement 120 s · adresse modifiée (création)"
    );

    // Champ d'adresse laisse vide : l'adresse reste.
    let kept = AlertWebhookInput {
        url: Some("  ".into()),
        is_enabled: false,
        ..form()
    };
    let (view, changed) = service.save(view.id, &kept).await.unwrap();
    assert!(!changed && view.url_valid && view.stations.is_empty());
    let audit = AlertWebhookService::audit_text(&view, changed, false);
    assert!(
        audit.contains(": désactivé, stations toutes,") && !audit.contains("adresse"),
        "{audit}"
    );
    let row = base.db.context().query::<AlertWebhookRow>().first().await.unwrap().unwrap();
    assert_eq!(row.url, url(ID), "stockée telle quelle en base, seul endroit");
    assert_eq!(service.resolve_url(view.id).await.unwrap().unwrap().secret(), url(ID));

    let (view, changed) = service
        .save(
            view.id,
            &AlertWebhookInput {
                url: Some(url("998877665544332211")),
                ..form()
            },
        )
        .await
        .unwrap();
    assert!(changed && !format!("{view:?}").contains(TOKEN));

    assert_eq!(service.delete(view.id).await.unwrap().unwrap().name, "Salon technique");
    assert!(service.delete(view.id).await.unwrap().is_none());
    assert!(service.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn invalid_entries_are_refused_with_a_clear_text_that_never_copies_the_address() {
    let base = TestDatabase::new().await;
    let service = AlertWebhookService::new(&base.db);
    let refuse = async |id: i32, change: fn(&mut AlertWebhookInput)| {
        let mut input = form();
        change(&mut input);
        let text = invalid(service.save(id, &input).await);
        assert!(!text.contains(TOKEN) && !text.contains(ID), "{text}");
        text
    };
    let http = refuse(0, |i| i.url = Some(url(ID).replace("https", "http"))).await;
    assert_eq!(http, AlertWebhookService::INVALID_URL_MESSAGE);
    assert_eq!(refuse(0, |i| i.url = None).await, AlertWebhookService::INVALID_URL_MESSAGE);
    assert!(refuse(0, |i| i.name.clear()).await.contains("Donnez un nom"));
    assert!(refuse(0, |i| i.name = "n".repeat(129)).await.contains("128 caractères"));
    assert_eq!(refuse(0, |i| i.name = url(ID)).await, AlertWebhookService::ADDRESS_IN_NAME_MESSAGE);
    assert!(
        refuse(0, |i| i.events = vec!["inconnu".into()])
            .await
            .contains("au moins un événement")
    );
    assert!(
        refuse(0, |i| i.group_seconds = 5)
            .await
            .contains("Délai de regroupement de 30 à 3600 secondes.")
    );
    assert!(
        refuse(0, |i| i.stations = (0..500).map(|n| format!("STATION{n}")).collect())
            .await
            .contains("Trop de stations")
    );
    assert!(refuse(77, |_| {}).await.contains("Webhook introuvable"));

    service.save(0, &form()).await.unwrap();
    assert!(refuse(0, |_| {}).await.contains("Un webhook s'appelle déjà « Salon technique »."));

    // Une adresse changee a la main dans la base ne se recopie pas.
    let changed = base
        .db
        .context()
        .query::<AlertWebhookRow>()
        .filter("1 = 1", params![])
        .update("`Url` = ?", params!["http://adresse-interne:8080/secret"])
        .await;
    assert_eq!(changed.unwrap(), 1);
    let view = service.list().await.unwrap().remove(0);
    assert!(!view.url_valid);
    assert_eq!(view.masked_url, "adresse non valide");
    assert!(service.resolve_url(view.id).await.unwrap().is_none());
}
