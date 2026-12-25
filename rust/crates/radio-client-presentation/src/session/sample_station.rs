//! Donnees de la station de demonstration : neutres (aucune station reelle) et realistes. L'element a l'antenne est un titre avec du temps devant lui :
//! l'enchainement automatique ne part pas des le lancement.

use chrono::{NaiveDateTime, TimeDelta, Timelike};
use radio_audio::TimeSpan;
use radio_automation::cartwall::{CartCell, CartwallLayout};
use radio_contracts::ItemKind;

use super::demo_station_factory::STATION_NAME;
use crate::{
    local_time::plus,
    view_models::{DeckState, EncoderStatusViewModel, ItemStatus, ItemTiming, ItemType, MainViewModel, PlaylistItemViewModel, PlayoutMode},
};

pub const SCREEN_NAME: &str = "Écran pub H15";

/// Type, artiste, titre, duree, intro, outro (secondes), categorie.
type Row = (ItemType, &'static str, &'static str, i64, i64, i64, &'static str);

const ROWS: [Row; 20] = [
    (ItemType::Jingle, "", "Radio Démo — Identifiant", 8, 0, 0, "Habillage"),
    (ItemType::Music, "Dua Lipa", "Houdini", 185, 12, 9, "Nouveauté"),
    (ItemType::Jingle, "", "Radio Démo — Virgule courte", 4, 0, 0, "Habillage"),
    (ItemType::Music, "The Weeknd", "Blinding Lights", 200, 27, 6, "Récurrent"),
    (ItemType::Music, "Angèle", "Bruxelles je t'aime", 194, 15, 12, "Gold"),
    (ItemType::Ad, "", "Spot Garage du centre", 30, 0, 0, "Pub"),
    (ItemType::Ad, "", "Spot Festival de l'été", 25, 0, 0, "Pub"),
    (ItemType::Ad, "", "Spot Boulangerie du marché", 20, 0, 0, "Pub"),
    (ItemType::News, "", "Flash info", 120, 0, 0, "Info"),
    (
        ItemType::Voicetrack,
        "Julie",
        "Voice track — après le flash",
        22,
        0,
        0,
        "Voice track",
    ),
    (ItemType::Music, "Stromae", "Alors on danse", 207, 20, 4, "Gold"),
    (ItemType::Music, "Harry Styles", "As It Was", 167, 11, 7, "Récurrent"),
    (ItemType::Music, "Aya Nakamura", "Djadja", 170, 14, 5, "Gold"),
    (ItemType::Jingle, "", "Radio Démo — Identifiant court", 4, 0, 0, "Habillage"),
    (ItemType::Music, "Clara Luciani", "Respire encore", 213, 18, 10, "Nouveauté"),
    (
        ItemType::Music,
        "Zaho de Sagazan",
        "La symphonie des éclairs",
        231,
        30,
        8,
        "Nouveauté",
    ),
    (ItemType::Bed, "", "Tapis météo 60 s", 60, 0, 0, "Tapis"),
    (ItemType::Music, "Daft Punk", "Get Lucky", 248, 22, 14, "Gold"),
    (ItemType::Music, "Eddy de Pretto", "Kid", 185, 9, 6, "Récurrent"),
    (ItemType::Jingle, "", "Radio Démo — Top horaire", 8, 0, 0, "Habillage"),
];

/// `now` et `utc` sont le meme instant, vu du poste et en temps universel.
pub fn populate(vm: &MainViewModel, now: NaiveDateTime, utc: NaiveDateTime) {
    vm.station_name.set(STATION_NAME);
    vm.has_control.set(true);
    vm.mode.set(PlayoutMode::Auto);
    let encoder = |name: &str, format: &str, listeners: Option<i32>| {
        let encoder = EncoderStatusViewModel::new(name, format);
        encoder.is_connected.set(listeners.is_some());
        encoder.is_stalled.set(listeners.is_none());
        encoder.listeners.set(listeners.unwrap_or_default());
        vm.encoders.push(encoder);
    };
    encoder("Icecast AAC", "AAC 128k", Some(214));
    encoder("Icecast MP3", "MP3 192k", Some(88));
    encoder("Contribution", "Opus 256k", None);

    let seconds = TimeSpan::from_secs;
    let items: Vec<_> = (1..)
        .zip(ROWS)
        .map(|(id, (kind, artist, title, length, intro, outro, category))| {
            PlaylistItemViewModel::new(id, kind, artist, title, seconds(length), seconds(intro), seconds(outro), category)
        })
        .collect();

    // Deja joues : les trois premiers, heure reelle.
    let mut t = now - TimeDelta::seconds(4 * 60 + 20);
    for (i, item) in items[..3].iter().enumerate() {
        item.status.set(ItemStatus::Played);
        item.scheduled_at.set(Some(t));
        item.played_at.set(Some(t + TimeDelta::seconds(if i == 1 { 3 } else { 0 })));
        t = plus(t, item.duration) - TimeDelta::seconds(3);
    }
    // Ecran pub groupe, le premier spot a heure fixe au prochain :15 ou :45 (au moins 6 min devant).
    for item in &items[5..=7] {
        item.screen.set(Some(SCREEN_NAME.to_owned()));
    }
    items[5].timing.set(ItemTiming::Hard);
    let mut hard_at = hour_of(now) + TimeDelta::minutes(15);
    while hard_at < now + TimeDelta::minutes(6) {
        hard_at += TimeDelta::minutes(30);
    }
    items[5].scheduled_at.set(Some(hard_at));
    items[8].timing.set(ItemTiming::Soft);
    items[12].status.set(ItemStatus::Missing);
    // Deux heures de log, comme sur une antenne : celle en cours, puis la suivante (en-tetes d'heure).
    let this_hour = hour_of(utc);
    for (i, item) in items.iter().enumerate() {
        let hour = if i < 14 { this_hour } else { this_hour + TimeDelta::hours(1) };
        item.log_hour_utc.set(Some(hour.and_utc().into()));
    }
    for item in items {
        vm.playlist.push(item);
    }

    // A l'antenne : « Blinding Lights » depuis 52 s (sur le deck A), le suivant charge sur le deck B.
    vm.load_next_into_free_deck();
    let deck = &vm.decks[0];
    if let Some(on_air) = deck.item.get() {
        let (elapsed, late) = (seconds(52), seconds(4));
        deck.state.set(DeckState::Playing);
        on_air.status.set(ItemStatus::Playing);
        on_air.played_at.set(Some(plus(now, -elapsed)));
        on_air.scheduled_at.set(Some(plus(now, -elapsed - late)));
        deck.position.set(elapsed);
        vm.current.set(Some(on_air));
        vm.remaining.set(deck.remaining());
        vm.offset.set(late);
    }
    vm.load_next_into_free_deck();
    vm.recompute_backtiming();
}

fn hour_of(time: NaiveDateTime) -> NaiveDateTime {
    time.date().and_hms_opt(time.hour(), 0, 0).unwrap_or(time)
}

/// Cartwall de la station de demonstration : deux pages 4x3, sons de demonstration distribues en boucle.
pub fn cartwall_layout(files: &[String]) -> CartwallLayout {
    const IMAGING: [(&str, &str); 11] = [
        ("Identifiant", "#E8B54A"),
        ("Virgule été", "#E8B54A"),
        ("Rires", "#8E9AAF"),
        ("Applaudissements", "#8E9AAF"),
        ("Météo", "#39B8B0"),
        ("Trafic", "#39B8B0"),
        ("Klaxon", "#E8B54A"),
        ("Top horaire", "#E8B54A"),
        ("Tapis info", "#8E9AAF"),
        ("Jingle court", "#E8B54A"),
        ("Impact", "#B48CFF"),
    ];
    let file = |i: usize| (!files.is_empty()).then(|| files[i % files.len()].clone());
    let mut layout = CartwallLayout::with_pages(2, 4, 3);
    layout.pages[0].name = "HABILLAGE".to_owned();
    layout.pages[1].name = "PUBS".to_owned();
    for (i, (label, color)) in IMAGING.into_iter().enumerate() {
        layout.pages[0].set(CartCell {
            label: label.to_owned(),
            color: color.to_owned(),
            file_path: file(i),
            fade_out_ms: 300,
            ..CartCell::empty(i as i32)
        });
    }
    for i in 0..5 {
        layout.pages[1].set(CartCell {
            label: format!("Spot {}", i + 1),
            color: "#F06A9B".to_owned(),
            file_path: file(i + 3),
            fade_out_ms: 1000,
            kind: ItemKind::Ad,
            ..CartCell::empty(i as i32)
        });
    }
    layout
}
