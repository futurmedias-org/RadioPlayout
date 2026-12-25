//! Encodeur « web » automatique vers l'Icecast maison (ADR-0049) : cree pour une station qui n'a pas de sortie vers lui, jamais en double, jamais
//! par-dessus une sortie reglee a la main ; la sortie creee ici suit l'Icecast maison tant que personne ne l'a modifiee.

use std::time::Duration;

use radio_contracts::{EncoderProfileDto, MetadataMode, StreamCodec, StreamServerKind};
use radio_server_core::encoders::{EncoderProfileService, HouseEncoderOutcome, HouseIcecast, HouseIcecastOptions};

use crate::common::{TestDatabase, add_station};
use crate::output;

fn house() -> HouseIcecastOptions {
    HouseIcecastOptions {
        port: 8000,
        source_password: Some("secret-source".into()),
        public_url: Some("https://flux.example.org".into()),
        ..HouseIcecastOptions::new("radio-server-icecast")
    }
}

struct Bench {
    base: TestDatabase,
    radio: i32,
    service: EncoderProfileService,
}

impl Bench {
    async fn new() -> Self {
        let base = TestDatabase::new().await;
        let radio = add_station(&base.db, "RADIO").await;
        let service = EncoderProfileService::new(&base.db);
        Bench { base, radio, service }
    }

    async fn ensure(&self, options: HouseIcecastOptions) -> (HouseEncoderOutcome, Option<EncoderProfileDto>) {
        let icecast = HouseIcecast::new(&self.base.db, options);
        icecast.ensure_encoder(self.radio, "RADIO", "Ma radio").await.unwrap()
    }

    async fn profiles(&self) -> Vec<EncoderProfileDto> {
        self.service.get(self.radio).await.unwrap()
    }

    /// Une sortie reglee a la main.
    async fn manual(&self, host: &str, mount: &str, url: Option<&str>) -> EncoderProfileDto {
        let dto = EncoderProfileDto {
            station_id: self.radio,
            password: "autre-mot-de-passe".into(),
            codec: StreamCodec::Aac,
            bitrate_kbps: 96,
            metadata_mode: MetadataMode::Immediate,
            metadata_delay_seconds: 0,
            url: url.map(str::to_owned),
            ..output("principal", host, mount)
        };
        self.service.save(&dto).await.unwrap()
    }
}

#[tokio::test]
async fn a_station_without_output_gets_a_128k_mp3_output_to_its_lowercase_mount_once() {
    let b = Bench::new().await;
    let (outcome, profile) = b.ensure(house()).await;
    assert_eq!(outcome, HouseEncoderOutcome::Created);
    let p = profile.unwrap();
    assert_eq!(
        (p.name.as_str(), p.mount.as_str(), p.host.as_str(), p.port),
        ("web", "/radio", "radio-server-icecast", 8000)
    );
    assert_eq!(p.password, "secret-source");
    assert_eq!(
        (p.codec, p.bitrate_kbps, p.server_kind),
        (StreamCodec::Mp3, 128, StreamServerKind::Icecast2)
    );
    assert_eq!(p.stream_name.as_deref(), Some("Ma radio"));
    assert!(p.is_enabled);

    assert_eq!(b.ensure(house()).await.0, HouseEncoderOutcome::AlreadyPresent);
    let all = b.profiles().await;
    assert_eq!(all.len(), 1, "jamais en double");
    let public = Some("https://flux.example.org/radio".to_owned());
    assert_eq!(HouseIcecast::stream_url(Some(&house()), &all), public);
    assert_eq!(house().public_url_for("RADIO"), public);
}

#[tokio::test]
async fn an_output_set_by_hand_is_never_overwritten() {
    let b = Bench::new().await;
    // Sortie existante vers le meme Icecast (nom complet du Service), autre point de montage, autre mot de passe : rien n'est cree ni modifie.
    let manual = b.manual("radio-server-icecast.radio.svc.cluster.local", "/direct", None).await;
    let (outcome, profile) = b.ensure(house()).await;
    assert_eq!(outcome, HouseEncoderOutcome::AlreadyPresent);
    assert_eq!(profile.unwrap().id, manual.id);
    let all = b.profiles().await;
    assert_eq!(all, [manual]);
    assert_eq!(
        HouseIcecast::stream_url(Some(&house()), &all).as_deref(),
        Some("https://flux.example.org/direct")
    );
}

#[tokio::test]
async fn a_new_public_address_replaces_the_old_listen_address_of_the_created_output() {
    let b = Bench::new().await;
    let old = HouseIcecastOptions {
        public_url: Some("http://interne.example.org:8000".into()),
        ..house()
    };
    let created = b.ensure(old).await.1.unwrap();
    assert_eq!(created.url.as_deref(), Some("http://interne.example.org:8000/radio"));

    let (outcome, refreshed) = b.ensure(house()).await;

    assert_eq!(outcome, HouseEncoderOutcome::Refreshed);
    let expected = EncoderProfileDto {
        url: Some("https://flux.example.org/radio".into()),
        ..created
    };
    assert_eq!(refreshed, Some(expected));
    assert_eq!(b.ensure(house()).await.0, HouseEncoderOutcome::AlreadyPresent, "une seule fois");
}

#[tokio::test]
async fn an_output_changed_by_hand_only_gets_its_old_listen_address_replaced() {
    let b = Bench::new().await;
    let manual = b
        .manual("radio-server-icecast", "/radio", Some("http://interne.example.org:8000/radio"))
        .await;

    let (outcome, refreshed) = b.ensure(house()).await;

    assert_eq!(outcome, HouseEncoderOutcome::Refreshed);
    let expected = EncoderProfileDto {
        url: Some("https://flux.example.org/radio".into()),
        ..manual
    };
    assert_eq!(
        refreshed,
        Some(expected),
        "ni le mot de passe, ni le format, ni rien d'autre ne bouge"
    );
    assert_eq!(b.ensure(house()).await.0, HouseEncoderOutcome::AlreadyPresent);
}

#[tokio::test]
async fn a_site_typed_by_hand_is_never_replaced() {
    for site in [Some("https://radio.example.com"), Some("https://radio.example.com/ecouter"), None] {
        let b = Bench::new().await;
        let manual = b.manual("radio-server-icecast", "/radio", site).await;
        let (outcome, profile) = b.ensure(house()).await;
        assert_eq!(outcome, HouseEncoderOutcome::AlreadyPresent);
        assert_eq!(profile.unwrap().url, manual.url);
    }
}

#[test]
fn the_listen_address_is_only_for_outputs_to_this_icecast_with_a_known_public_address() {
    let local = output("web", "radio-server-icecast", "/radio");
    assert_eq!(house().listen_url(&local).as_deref(), Some("https://flux.example.org/radio"));
    let elsewhere = output("web", "flux.hebergeur.example", "/radio");
    assert_eq!(
        house().listen_url(&elsewhere),
        None,
        "une sortie vers un hebergeur garde son adresse de serveur"
    );
    let unknown = HouseIcecastOptions {
        public_url: None,
        ..house()
    };
    assert_eq!(unknown.listen_url(&local), None);
}

#[tokio::test]
async fn an_output_to_another_server_on_the_same_mount_counts_and_a_taken_name_is_avoided() {
    let b = Bench::new().await;
    let external = |station_id, name, mount| EncoderProfileDto {
        station_id,
        ..output(name, "flux.hebergeur.example", mount)
    };
    b.service.save(&external(b.radio, "web", "/autre-chose")).await.unwrap();
    let (outcome, created) = b.ensure(house()).await;
    assert_eq!(
        outcome,
        HouseEncoderOutcome::Created,
        "la sortie existante ne vise pas l'Icecast maison"
    );
    assert_eq!(
        created.unwrap().name,
        "web-auto",
        "« web » est deja pris par une sortie reglee a la main"
    );

    // Une autre station a deja une sortie externe sur son point de montage : rien n'est cree.
    let autre = add_station(&b.base.db, "AUTRE").await;
    b.service.save(&external(autre, "externe", "/autre")).await.unwrap();
    let icecast = HouseIcecast::new(&b.base.db, house());
    let (outcome, _) = icecast.ensure_encoder(autre, "AUTRE", "Autre radio").await.unwrap();
    assert_eq!(outcome, HouseEncoderOutcome::AlreadyPresent);
    assert_eq!(b.service.get(autre).await.unwrap().len(), 1);
}

/// Correctif Rust : « web » et « web-auto » deja pris a la main, la C# remplacait la seconde.
#[tokio::test]
async fn both_names_taken_by_hand_are_left_alone() {
    let b = Bench::new().await;
    for name in ["web", "Web-Auto"] {
        let dto = EncoderProfileDto {
            station_id: b.radio,
            ..output(name, "flux.hebergeur.example", &format!("/{name}"))
        };
        b.service.save(&dto).await.unwrap();
    }
    let before = b.profiles().await;
    let (outcome, created) = b.ensure(house()).await;
    assert_eq!(outcome, HouseEncoderOutcome::Created);
    assert_eq!(created.unwrap().name, "web-auto-2");
    let after = b.profiles().await;
    assert_eq!(after.len(), 3);
    assert!(before.iter().all(|p| after.contains(p)));
}

#[tokio::test]
async fn without_source_password_nothing_is_created() {
    let b = Bench::new().await;
    let options = HouseIcecastOptions {
        source_password: None,
        ..house()
    };
    assert_eq!(b.ensure(options).await, (HouseEncoderOutcome::NoPassword, None));
    assert!(b.profiles().await.is_empty());
}

#[tokio::test]
async fn the_automatic_output_follows_the_house_icecast_until_someone_edits_it() {
    let b = Bench::new().await;
    let with_password = |password: &str| HouseIcecastOptions {
        source_password: Some(password.into()),
        ..house()
    };
    b.ensure(house()).await;
    // Mot de passe source change (secret regenere) : la sortie automatique, jamais retouchee, suit.
    let (outcome, profile) = b.ensure(with_password("nouveau-secret")).await;
    assert_eq!(outcome, HouseEncoderOutcome::Refreshed);
    assert_eq!(profile.unwrap().password, "nouveau-secret");

    // Modifiee a la main (debit) : plus jamais touchee, meme si l'Icecast maison change encore.
    let edited = EncoderProfileDto {
        bitrate_kbps: 192,
        ..b.profiles().await.remove(0)
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    b.service.save(&edited).await.unwrap();
    assert_eq!(b.ensure(with_password("troisieme")).await.0, HouseEncoderOutcome::AlreadyPresent);
    let after = b.profiles().await;
    assert_eq!(after.len(), 1);
    assert_eq!((after[0].password.as_str(), after[0].bitrate_kbps), ("nouveau-secret", 192));
}

#[test]
fn options_are_read_from_the_radio_icecast_variables() {
    assert!(HouseIcecastOptions::from_config(|_| None).is_none(), "sans RADIO_ICECAST_HOST");
    let options = HouseIcecastOptions::from_config(|key| {
        let value = match key {
            "ICECAST_HOST" => "radio-server-icecast",
            "ICECAST_PORT" => "8010",
            "ICECAST_SOURCE_PASSWORD" => "s3cret",
            "ICECAST_PUBLIC_URL" => "https://flux.example.org/",
            _ => return None,
        };
        Some(value.to_owned())
    })
    .unwrap();
    assert_eq!((options.host.as_str(), options.port), ("radio-server-icecast", 8010));
    assert_eq!(options.source_password.as_deref(), Some("s3cret"));
    assert_eq!(
        options.public_url.as_deref(),
        Some("https://flux.example.org"),
        "barre finale retiree"
    );
    assert_eq!(options.source_user, "source");
    assert_eq!(HouseIcecastOptions::mount_for("Radio_2"), "/radio_2");
    assert!(
        !format!("{options} {options:?}").contains("s3cret"),
        "jamais le mot de passe au journal"
    );
}
