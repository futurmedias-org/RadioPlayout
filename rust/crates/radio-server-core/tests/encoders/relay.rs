//! Sorties relayees (ADR-0051) : refus clair si le format differe. (Le relais lui-meme se teste dans
//! `radio-server-encoders`, sa prise en compte par les encodeurs d'une station avec `StationEncoderRunner`.)

use radio_contracts::{EncoderProfileDto, EncoderSignalSource, MetadataMode, StreamCodec};
use radio_server_core::encoders::{EncoderProfileService, relay_rules};
use radio_server_data::{EncoderProfileRow, params};

use crate::common::{TestDatabase, add_station, invalid, sql};
use crate::output;

fn local() -> EncoderProfileDto {
    EncoderProfileDto {
        id: 1,
        password: "motdepasse".into(),
        stream_name: Some("Ma radio".into()),
        is_public: true,
        ..output("web", "icecast-local", "/radio")
    }
}

fn external() -> EncoderProfileDto {
    EncoderProfileDto {
        id: 2,
        password: "autre".into(),
        stream_name: Some("Ma radio".into()),
        is_public: true,
        metadata_mode: MetadataMode::Immediate,
        metadata_delay_seconds: 0,
        ..output("externe", "flux.example.org", "/flux")
    }
}

struct Bench {
    base: TestDatabase,
    station: i32,
    service: EncoderProfileService,
}

impl Bench {
    async fn new() -> Self {
        let base = TestDatabase::new().await;
        let station = add_station(&base.db, "RADIO").await;
        let service = EncoderProfileService::new(&base.db);
        Bench { base, station, service }
    }

    async fn save(&self, dto: EncoderProfileDto) -> EncoderProfileDto {
        let dto = EncoderProfileDto {
            id: 0,
            station_id: self.station,
            ..dto
        };
        self.service.save(&dto).await.unwrap()
    }

    async fn seed(&self) -> (EncoderProfileDto, EncoderProfileDto) {
        (self.save(local()).await, self.save(external()).await)
    }

    async fn relay(&self, name: &str) -> Option<String> {
        let mut db = self.base.db.context();
        let row = db
            .query::<EncoderProfileRow>()
            .filter("`StationId` = ? AND `Name` = ?", params![self.station, name]);
        row.first().await.unwrap().unwrap().relay_from_mount
    }

    async fn set(&self, name: &str, mount: &str) -> Option<String> {
        self.service.set_relay(self.station, name, Some(mount)).await.unwrap()
    }

    async fn refused(&self, name: &str, mount: &str) -> String {
        invalid(self.service.set_relay(self.station, name, Some(mount)).await)
    }
}

#[tokio::test]
async fn a_relay_whose_format_differs_is_refused_clearly_and_nothing_is_written() {
    for (codec, bitrate_kbps, sample_rate, channels, word) in [
        (StreamCodec::Aac, 128, 48000, 2, "codec"),
        (StreamCodec::Mp3, 192, 48000, 2, "débit"),
        (StreamCodec::Mp3, 128, 44100, 2, "fréquence"),
        (StreamCodec::Mp3, 128, 48000, 1, "canaux"),
    ] {
        let b = Bench::new().await;
        b.save(local()).await;
        b.save(EncoderProfileDto {
            codec,
            bitrate_kbps,
            sample_rate,
            channels,
            ..external()
        })
        .await;
        let text = b.refused("externe", "/radio").await;
        assert!(
            text.starts_with("Relais refusé") && text.contains(word) && text.contains("réencodé"),
            "{text}"
        );
        assert_eq!(b.relay("externe").await, None);
    }
}

#[tokio::test]
async fn other_refusals_say_why() {
    let b = Bench::new().await;
    b.save(local()).await;
    b.save(EncoderProfileDto {
        extra_ffmpeg_args: Some("-ar 44100".into()),
        ..external()
    })
    .await;
    assert!(b.refused("externe", "/radio").await.contains("arguments ffmpeg"));
    assert!(b.refused("externe", "/inconnu").await.contains("aucune sortie Icecast"));
    assert!(
        b.refused("web", "/radio").await.contains("aucune sortie Icecast"),
        "elle ne se cherche pas elle-meme comme source"
    );
    let named = |name: &str, mount: &str, codec| EncoderProfileDto {
        name: name.into(),
        mount: mount.into(),
        codec,
        ..external()
    };
    b.save(named("ogg", "/ogg", StreamCodec::Opus)).await;
    assert!(b.refused("ogg", "/ogg2").await.contains("aucune sortie"));

    let refusal = |target: EncoderProfileDto, source: EncoderProfileDto, relayed| {
        relay_rules::refusal(&target, Some(&source), "/radio", relayed).unwrap()
    };
    let opus = |dto| EncoderProfileDto {
        codec: StreamCodec::Opus,
        ..dto
    };
    assert!(refusal(opus(external()), opus(local()), false).contains("MP3 et AAC"));
    let disabled = EncoderProfileDto {
        is_enabled: false,
        ..local()
    };
    assert!(refusal(external(), disabled, false).contains("désactivée"));
    assert!(refusal(external(), local(), true).contains("relayée"));
    let dry = EncoderProfileDto {
        signal_source: EncoderSignalSource::Dry,
        ..local()
    };
    assert!(refusal(external(), dry, false).contains("signal"));
    let same = EncoderProfileDto {
        host: "icecast-local".into(),
        mount: "/radio".into(),
        port: 8000,
        ..external()
    };
    assert!(refusal(same, local(), false).contains("montage local"));

    // Une sortie que d'autres recopient ne devient pas relayee a son tour.
    b.save(named("deuxieme", "/flux2", StreamCodec::Mp3)).await;
    b.set("deuxieme", "/radio").await;
    assert!(b.refused("web", "/flux2").await.contains("relayée"));
}

#[tokio::test]
async fn a_valid_relay_is_stored_and_removed_and_the_server_stops_encoding_it() {
    let b = Bench::new().await;
    let (_, external) = b.seed().await;
    let radio = Some("/radio".to_owned());
    assert_eq!(b.set("externe", "radio").await, radio);
    assert_eq!(b.relay("externe").await, radio);
    let encoded = b.service.get_server_encoders(b.station).await.unwrap();
    assert_eq!(encoded.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["web"]);
    assert_eq!(
        b.service.get(b.station).await.unwrap().len(),
        2,
        "le poste et l'administration la voient toujours"
    );
    assert!(b.service.get_relays(b.station).await.unwrap().contains_key(&external.id));
    assert_eq!(b.service.count_active_relays(b.station).await.unwrap(), 1);
    assert!(b.service.set_enabled(b.station, "externe", false).await.unwrap());
    assert_eq!(b.service.count_active_relays(b.station).await.unwrap(), 0);

    assert_eq!(b.set("externe", "off").await, None);
    assert_eq!(b.relay("externe").await, None);
    assert_eq!(b.service.get_server_encoders(b.station).await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_change_from_the_console_keeps_the_relay_and_cannot_break_its_format() {
    let b = Bench::new().await;
    let (local, external) = b.seed().await;
    b.set("externe", "/radio").await;

    // Le poste renvoie une sortie sans connaitre le relais (contrat inchange).
    let renamed = EncoderProfileDto {
        stream_name: Some("Autre nom".into()),
        ..external.clone()
    };
    b.service.save(&renamed).await.unwrap();
    assert_eq!(b.relay("externe").await.as_deref(), Some("/radio"));

    let bitrate = |dto: &EncoderProfileDto| EncoderProfileDto {
        bitrate_kbps: 192,
        ..dto.clone()
    };
    assert!(invalid(b.service.save(&bitrate(&external)).await).contains("Sortie relayée"));
    assert!(invalid(b.service.save(&bitrate(&local)).await).contains("recopie ce montage"));
    let moved = EncoderProfileDto {
        mount: "/autre".into(),
        ..local.clone()
    };
    assert!(invalid(b.service.save(&moved).await).contains("retirez d'abord"));
    // Sans rapport avec le format : permis.
    let named = EncoderProfileDto {
        stream_name: Some("Encore un nom".into()),
        ..local
    };
    b.service.save(&named).await.unwrap();
}

#[tokio::test]
async fn an_older_sqlite_database_receives_the_column() {
    let b = Bench::new().await;
    sql(&b.base.db, "ALTER TABLE EncoderProfiles DROP COLUMN RelayFromMount").await;
    b.service.get(b.station).await.unwrap_err();
    b.base.db.initialize_schema().await.unwrap();
    assert!(b.service.get(b.station).await.unwrap().is_empty());
    b.base.db.initialize_schema().await.unwrap(); // idempotent
}
