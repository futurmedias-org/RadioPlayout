//! Porte de `Airchecks/AircheckArchiveMariaDbTests.cs` : le stockage S3 des piges sur le fournisseur de production.

use std::sync::Arc;

use chrono::{NaiveDate, TimeDelta};
use radio_contracts::{DateTime, StreamCodec, TimeZone};
use radio_server_core::airchecks::{
    AircheckArchiveOptions, AircheckArchiveService, AircheckS3Input, AircheckS3SettingsStore, ArchiveStation,
};
use radio_server_data::{AircheckArchiveRow, params};
use radio_server_encoders::AircheckCatalog;

use crate::common::fake_s3::{ACCESS_KEY, BUCKET, FakeS3, SECRET_KEY};
use crate::common::{Clock, TempDir, maria, secret_box, touch};

#[tokio::test]
async fn a_full_round_works_on_mariadb_and_survives_a_restart() {
    let Some(maria) = maria().await else { return };
    let s3 = FakeS3::start().await;
    let root = TempDir::new("s3-maria");
    let secrets = secret_box();
    let clock = Clock::at(DateTime::utc(2026, 9, 24, 8, 30, 0));
    let catalog = Arc::new(AircheckCatalog::new(root.path(), "RADIO", TimeZone::UTC, StreamCodec::Mp3, None));
    let day = NaiveDate::from_ymd_opt(2026, 9, 23).unwrap();
    let path = catalog.path_for(day, 5);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, vec![0; 200_000]).unwrap();
    let written = clock.now() - TimeDelta::hours(3);
    touch(&path, written);
    let old = "piges/RADIO/2026-08-01/07.mp3";
    s3.put("piges/RADIO/2026-09-22/07.mp3", vec![0; 1500]);
    s3.put(old, vec![0; 1500]);

    let store = AircheckS3SettingsStore::new(&maria.db, Some(secrets.clone()));
    let input = AircheckS3Input {
        enabled: true,
        endpoint: Some(s3.endpoint()),
        region: None,
        bucket: Some(BUCKET.into()),
        prefix: Some("piges".into()),
        access_key: Some(ACCESS_KEY.into()),
        secret_key: Some(SECRET_KEY.into()),
        path_style: true,
        local_keep_hours: 1,
        max_upload_mbps: 10_000,
    };
    store.save(&input).await.unwrap();
    assert_eq!(store.load().await.unwrap().settings.unwrap().secret_key, SECRET_KEY);

    let start = || {
        let options = AircheckArchiveOptions {
            utc_now: clock.reader(),
            ..Default::default()
        };
        let service = Arc::new(AircheckArchiveService::new(&maria.db, Some(secrets.clone()), options));
        service.attach(ArchiveStation {
            code: "RADIO".into(),
            catalog: catalog.clone(),
            retention_days: Some(Arc::new(|| 30)),
            incident: None,
        });
        let visible = service.clone();
        catalog.set_remote_hours(Some(Arc::new(move || visible.visible_hours("RADIO"))));
        service
    };
    let service = start();
    service.cycle(true, true).await;
    assert!(s3.has("piges/RADIO/2026-09-23/05.mp3"));
    assert!(!s3.has(old), "plus vieux que la rétention");
    let found = catalog.find(NaiveDate::from_ymd_opt(2026, 9, 22).unwrap(), 7).unwrap();
    assert_eq!(found.size_bytes, 1500, "trouvée par l'inventaire");
    service.dispose().await;

    let mut db = maria.db.context();
    let row = db
        .query::<AircheckArchiveRow>()
        .filter("`LocalDate` = ? AND `Hour` = ?", params![day, 5]);
    let row = row.first().await.unwrap().unwrap();
    assert!(row.verified_at_utc.is_some());
    let kept = row.source_last_write_utc.unwrap().with_kind(written.kind());
    assert!(
        (kept - written).abs() < TimeDelta::seconds(1),
        "la date du fichier se relit assez juste pour le reconnaître"
    );

    // Redemarrage, conservation passee : pas de renvoi, le fichier part, l'heure reste listee.
    clock.advance(TimeDelta::hours(2));
    let puts = s3.count("PUT");
    let service = start();
    service.cycle(true, false).await;
    assert_eq!(s3.count("PUT"), puts);
    assert!(!path.exists());
    assert_eq!(catalog.find(day, 5).unwrap().size_bytes, 200_000);
    service.dispose().await;
    maria.drop().await;
}
