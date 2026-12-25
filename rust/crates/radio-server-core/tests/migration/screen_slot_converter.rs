//! Porte des deux tests `Clock_screens_…` de `Scheduling/ScreensInHourServiceTests.cs` : mise en place des creneaux Ecran sur des horloges du staging
//! (conversion des AdBreak, positions mAirList d'une base source simulee). Les horloges et les listes sont celles qu'un `ScreenClocks` de test garde ; la
//! base ne sert qu'aux campagnes.

use std::sync::Mutex;

use chrono::Days;
use radio_contracts::{ClockDto, ClockSlotDto, ClockSlotKind, DateTime, LogListDto};
use radio_server_core::Result;
use radio_server_core::migration::{
    InMemoryMairListSource, MairListMapping, MairListSnapshot, MlTemplate, ScreenClocks, ScreenSlotConverter,
};
use radio_server_data::{AdCampaign, AdCampaignSlot};
use radio_server_encoders::BoxFuture;

use super::mair_list_mapping::{folder, subplaylist};
use crate::common::{TestDatabase, add_station};

const PUB15: i32 = 1;
const PUB45: i32 = 2;

fn slot(position: i32, kind: ClockSlotKind, label: Option<&str>) -> ClockSlotDto {
    ClockSlotDto {
        id: position + 1,
        position,
        kind,
        label: label.map(str::to_owned),
        block: 1,
        ..Default::default()
    }
}

fn at(slot: ClockSlotDto, offset_ms: i32, timing: i32) -> ClockSlotDto {
    ClockSlotDto { offset_ms, timing, ..slot }
}

fn until(slot: ClockSlotDto, fill_until_ms: i32) -> ClockSlotDto {
    let fill_until_ms = Some(fill_until_ms);
    ClockSlotDto { fill_until_ms, ..slot }
}

#[derive(Default)]
struct Clocks {
    lists: Vec<LogListDto>,
    clocks: Mutex<Vec<ClockDto>>,
}

impl ScreenClocks for Clocks {
    fn lists(&self, _: i32) -> BoxFuture<'_, Result<Vec<LogListDto>>> {
        Box::pin(async { Ok(self.lists.clone()) })
    }

    fn clocks(&self, _: i32) -> BoxFuture<'_, Result<Vec<ClockDto>>> {
        Box::pin(async { Ok(self.clocks.lock().unwrap().clone()) })
    }

    fn save_clock<'a>(&'a self, clock: &'a ClockDto) -> BoxFuture<'a, Result<()>> {
        let mut clocks = self.clocks.lock().unwrap();
        *clocks.iter_mut().find(|c| c.id == clock.id).unwrap() = clock.clone();
        Box::pin(async { Ok(()) })
    }
}

impl Clocks {
    /// Horloges comme sur le staging : FLUX converti a la main avec deux AdBreak (15:00 / 45:00 H), NUIT importee de mAirList sans ecran, STD locale.
    fn staging(station_id: i32) -> Self {
        use ClockSlotKind::*;
        let list = |id, code: &str, minute, target_ms| LogListDto {
            id,
            station_id,
            code: code.into(),
            name: format!("Ecran pub H{minute}"),
            insert_offset_min: Some(minute),
            sort_order: minute,
            target_ms: Some(target_ms),
        };
        let main = LogListDto {
            station_id,
            code: "MAIN".into(),
            name: "Principale".into(),
            ..Default::default()
        };
        let clock = |id, code: &str, name: &str, slots| ClockDto {
            id,
            station_id,
            code: code.into(),
            name: name.into(),
            slots,
            ..Default::default()
        };
        let courts = Some("JINGLE COURTS");
        let flux = vec![
            slot(0, Pick, Some("TOP HORAIRE AUTO")),
            until(slot(1, Fill, Some("Bloc 1")), 870_000),
            at(slot(2, AdBreak, None), 900_000, 1),
            slot(3, Pick, courts),
            until(slot(4, Fill, Some("Bloc 2")), 2_660_000),
            at(slot(5, AdBreak, None), 2_700_000, 1),
            slot(6, Pick, courts),
            slot(7, Fill, Some("Bloc 3 (fin d'heure)")),
            at(slot(8, Marker, Some("Fin de L'heure")), 3_600_000, 1),
        ];
        let nuit = vec![
            at(slot(0, Marker, Some("Start")), 0, 2),
            slot(1, Pick, Some("TOP HORAIRE AUTO")),
            until(slot(2, Fill, Some("Bloc 1")), 870_000),
            slot(3, Pick, courts),
            until(slot(4, Fill, Some("Bloc 2")), 2_660_000),
            slot(5, Pick, courts),
            slot(6, Fill, Some("Bloc 3 (fin d'heure)")),
            at(slot(7, Marker, Some("Fin")), 3_600_000, 2),
        ];
        Clocks {
            lists: vec![main, list(PUB15, "PUB15", 15, 95_000), list(PUB45, "PUB45", 45, 80_000)],
            clocks: Mutex::new(vec![
                clock(1, "FLUX_GENERAL_SANS_INFO", "FLUX - General sans info", flux),
                clock(2, "FLUX_NUIT", "FLUX - Nuit", nuit),
                clock(3, "STD", "Heure standard", vec![slot(0, Fill, None)]),
            ]),
        }
    }

    fn slots(&self, clock: usize) -> Vec<ClockSlotDto> {
        self.clocks.lock().unwrap()[clock].slots.clone()
    }
}

/// Base mAirList d'origine simulee (mairlist_src) : les deux modeles d'heure avec leurs AllFromSubPlaylist, dossiers et sous-playlists.
fn mair_list_source() -> InMemoryMairListSource {
    let body = r#"<DBTemplateItem Class="Random" Folder="18"/><DBTemplateItem Class="MusicBlock" Duration="870.000"/>
        <DBTemplateItem Class="AllFromSubPlaylist" SubPlaylist="1" Duration="110.000"/><DBTemplateItem Class="Random" Folder="12"/>
        <DBTemplateItem Class="MusicBlock" Block="2" Duration="1650.000"/>
        <DBTemplateItem Class="AllFromSubPlaylist" SubPlaylist="2" Duration="100.000"/>
        <DBTemplateItem Class="Random" Folder="12"/><DBTemplateItem Class="MusicFill" Block="3" Infinite="true"/>"#;
    let template = |idx, name: &str| MlTemplate {
        idx,
        name: name.into(),
        xml: format!(
            r#"<DBTemplate><DBTemplateItem Class="StartOfHour" ItemTitle="Start" Timing="Soft"/>{body}<DBTemplateItem Class="EndOfHour" ItemTitle="Fin" Timing="Soft" FixTime="01:00:00"/></DBTemplate>"#
        ),
    };
    let snapshot = MairListSnapshot {
        folders: vec![
            folder(2, None, "2 HABILLAGE"),
            folder(12, Some(2), "JINGLE COURTS"),
            folder(18, Some(2), "TOP HORAIRE AUTO"),
        ],
        subplaylists: vec![subplaylist(1, "Ecran pub H15", 95), subplaylist(2, "Ecran pub H45", 80)],
        templates: vec![template(2, "FLUX - General sans info"), template(3, "FLUX - Nuit")],
        ..Default::default()
    };
    InMemoryMairListSource::new(snapshot, Vec::new())
}

#[tokio::test]
async fn clock_screens_converts_the_staging_ad_breaks_and_adds_the_mairlist_positions_once() {
    use ClockSlotKind::*;
    let base = TestDatabase::new().await;
    let station = add_station(&base.db, "RADIO").await;
    let clocks = Clocks::staging(station);
    let (flux, std) = (clocks.slots(0), clocks.slots(2));
    let converter = ScreenSlotConverter::new(&base.db, &clocks);
    let (source, mapping) = (mair_list_source(), MairListMapping::default());

    let dry = converter.run(station, Some(&source), true, &mapping).await.unwrap();
    assert_eq!((dry.converted, dry.added), (2, 2));
    assert!(dry.to_string().contains("(simulation : rien n'est écrit)"));
    assert_eq!(clocks.slots(0), flux, "simulation : rien n'est ecrit");

    let report = converter.run(station, Some(&source), false, &mapping).await.unwrap();
    let text = report.to_string();
    for part in [
        "FLUX_GENERAL_SANS_INFO",
        "→ Écran « Ecran pub H15 » (PUB15), heure fixe 15:00",
        "→ Écran « Ecran pub H45 » (PUB45), heure fixe 45:00",
        "créneaux Écran en place après conversion", // FLUX a ses ecrans (convertis) : pas de positions mAirList en plus
        "+ Écran « Ecran pub H15 » (PUB15) après le créneau 3 « Bloc 1 »",
    ] {
        assert!(text.contains(part), "{text}");
    }
    assert_eq!((report.converted, report.added, report.clocks_changed), (2, 2, 2));

    let f = clocks.slots(0);
    let kinds = |slots: &[ClockSlotDto]| slots.iter().map(|s| s.kind).collect::<Vec<_>>();
    assert_eq!(kinds(&f), [Pick, Fill, ListInsert, Pick, Fill, ListInsert, Pick, Fill, Marker]);
    let screen = |s: &ClockSlotDto| (s.log_list_id, s.offset_ms, s.timing, s.label.clone());
    assert_eq!(
        screen(&f[2]),
        (Some(PUB15), 900_000, 1, Some("Ecran pub H15".into())),
        "heure et timing gardes"
    );
    assert_eq!(screen(&f[5]), (Some(PUB45), 2_700_000, 1, Some("Ecran pub H45".into())));
    let others = |slots: &[ClockSlotDto], screen| slots.iter().filter(|s| s.kind != screen).cloned().collect::<Vec<_>>();
    assert_eq!(
        others(&f, ListInsert),
        others(&flux, AdBreak),
        "les autres creneaux ne changent pas"
    );

    let n = clocks.slots(1);
    assert_eq!(
        kinds(&n),
        [Marker, Pick, Fill, ListInsert, Pick, Fill, ListInsert, Pick, Fill, Marker]
    );
    let at = |s: &ClockSlotDto| (s.log_list_id, s.timing, s.offset_ms);
    assert_eq!(
        at(&n[3]),
        (Some(PUB15), 0, 0),
        "apres le bloc 1, enchaine, comme l'AllFromSubPlaylist d'origine"
    );
    assert_eq!(n[6].log_list_id, Some(PUB45), "apres le bloc 2");
    assert_eq!(n.iter().map(|s| s.position).collect::<Vec<_>>(), (0..10).collect::<Vec<_>>());
    assert_eq!(clocks.slots(2), std, "horloge sans modele mAirList : inchangee");

    let again = converter.run(station, Some(&source), false, &mapping).await.unwrap();
    assert_eq!(
        (again.converted, again.added, again.clocks_changed, again.already_equipped),
        (0, 0, 0, 2),
        "relancer ne double rien"
    );
}

#[tokio::test]
async fn clock_screens_keeps_ad_breaks_when_campaigns_book_the_main_list() {
    let base = TestDatabase::new().await;
    let station = add_station(&base.db, "RADIO").await;
    let clocks = Clocks::staging(station);
    let mut db = base.db.context();
    let mut spot = crate::common::item(station, "", "Spot", "/p/spot.wav");
    db.add(&mut spot).await.unwrap();
    let today = DateTime::utc_now().date();
    let mut campaign = AdCampaign {
        station_id: station,
        name: "Garage".into(),
        media_item_id: spot.id,
        start_date: today - Days::new(1),
        end_date: today + Days::new(30),
        slots: vec![AdCampaignSlot {
            day_of_week: 1,
            hour: 8,
            log_list_id: LogListDto::MAIN_ID,
            ..Default::default()
        }],
        ..Default::default()
    };
    db.add(&mut campaign).await.unwrap();

    let converter = ScreenSlotConverter::new(&base.db, &clocks);
    let report = converter.run(station, None, false, &MairListMapping::default()).await.unwrap();
    assert_eq!(report.converted, 0);
    assert!(report.warnings.iter().any(|w| w.contains("réservent la liste principale")));
    let kept = clocks.slots(0).iter().filter(|s| s.kind == ClockSlotKind::AdBreak).count();
    assert_eq!(kept, 2);
}
