//! Donnees de la maquette : une antenne sans serveur, pour les essais et le mode de conception.

use chrono::{NaiveDateTime, TimeDelta, Timelike};
use radio_audio::TimeSpan;
use radio_automation::cartwall::{CartCell, CartwallLayout};
use radio_contracts::ItemKind;

use crate::{
    local_time::plus,
    services::local_now,
    view_models::{DeckState, EncoderStatusViewModel, ItemStatus, ItemTiming, ItemType, MainViewModel, PlaylistItemViewModel, PlayoutMode},
};

/// Type, artiste, titre, duree, intro, outro (secondes), categorie.
type Row = (ItemType, &'static str, &'static str, i64, i64, i64, &'static str);

const ROWS: [Row; 18] = [
    (ItemType::Jingle, "ID", "Radio Démo — Jingle top horaire", 8, 0, 0, "ID"),
    (ItemType::Music, "Dua Lipa", "Houdini", 185, 12, 9, "Current"),
    (ItemType::Music, "The Weeknd", "Blinding Lights", 200, 27, 6, "Recurrent"),
    (ItemType::Jingle, "Sweeper", "Le son de votre été", 6, 0, 0, "Sweeper"),
    (ItemType::Music, "Angèle", "Bruxelles je t'aime", 194, 15, 12, "Gold"),
    (ItemType::Ad, "Pub", "Tunnel pub 09:15 — 4 spots", 118, 0, 0, "Pub"),
    (ItemType::News, "Info", "Flash info national", 180, 0, 0, "News"),
    (ItemType::Voicetrack, "Julie", "VT — après le flash", 22, 0, 0, "Voicetrack"),
    (ItemType::Music, "Stromae", "Alors on danse", 207, 20, 4, "Gold"),
    (ItemType::Music, "Harry Styles", "As It Was", 167, 11, 7, "Recurrent"),
    (ItemType::Music, "Aya Nakamura", "Djadja", 170, 14, 5, "Gold"),
    (ItemType::Jingle, "ID", "Radio Démo — Jingle court", 4, 0, 0, "ID"),
    (ItemType::Music, "Clara Luciani", "Respire encore", 213, 18, 10, "Current"),
    (
        ItemType::Music,
        "Zaho de Sagazan",
        "La symphonie des éclairs",
        231,
        30,
        8,
        "Current",
    ),
    (ItemType::Bed, "Bed", "Tapis météo 60 s", 60, 0, 0, "Bed"),
    (ItemType::Music, "Daft Punk", "Get Lucky", 248, 22, 14, "Gold"),
    (ItemType::Music, "Eddy de Pretto", "Kid", 185, 9, 6, "Recurrent"),
    (ItemType::Jingle, "ID", "Radio Démo — Jingle top horaire", 8, 0, 0, "ID"),
];

/// Prochain quart d'heure :15 ou :45, au moins 2 min dans le futur.
fn next_hard_time(now: NaiveDateTime) -> NaiveDateTime {
    let into_hour =
        TimeDelta::minutes(now.minute().into()) + TimeDelta::seconds(now.second().into()) + TimeDelta::nanoseconds(now.nanosecond().into());
    let mut at = now - into_hour + TimeDelta::minutes(15);
    while at < now + TimeDelta::minutes(2) {
        at += TimeDelta::minutes(30);
    }
    at
}

pub fn populate(vm: &MainViewModel) {
    vm.station_name.set("RADIO DÉMO".to_owned());
    vm.has_control.set(true);
    vm.mode.set(PlayoutMode::Auto);
    let encoder = |name: &str, format: &str, listeners: Option<i32>| {
        let encoder = EncoderStatusViewModel::new(name, format);
        encoder.is_connected.set(listeners.is_some());
        encoder.listeners.set(listeners.unwrap_or_default());
        vm.encoders.push(encoder);
    };
    encoder("Icecast AAC", "AAC 128k", Some(214));
    encoder("Icecast MP3", "MP3 192k", Some(88));
    encoder("Contribution", "Opus 256k", None);

    let now = local_now();
    let seconds = TimeSpan::from_secs;
    let items: Vec<_> = (1..)
        .zip(ROWS)
        .map(|(id, (kind, artist, title, length, intro, outro, category))| {
            PlaylistItemViewModel::new(id, kind, artist, title, seconds(length), seconds(intro), seconds(outro), category)
        })
        .collect();
    // Deja joues : les trois premiers, avec leur heure reelle.
    let mut t = now - TimeDelta::minutes(7);
    for (i, item) in items[..3].iter().enumerate() {
        item.status.set(ItemStatus::Played);
        item.scheduled_at.set(Some(t));
        item.played_at.set(Some(t + TimeDelta::seconds(if i == 1 { 4 } else { 0 })));
        t = plus(t, item.duration) - TimeDelta::seconds(3);
    }
    items[5].timing.set(ItemTiming::Hard);
    items[5].scheduled_at.set(Some(next_hard_time(now)));
    items[6].timing.set(ItemTiming::Soft);
    items[10].status.set(ItemStatus::Missing);
    for item in items {
        vm.playlist.push(item);
    }

    // Le premier element a venir est a l'antenne depuis 40 s au plus, le suivant est charge.
    vm.load_next_into_free_deck();
    let deck = &vm.decks[0];
    if let Some(item) = deck.item.get() {
        deck.state.set(DeckState::Playing);
        item.status.set(ItemStatus::Playing);
        let elapsed = seconds(40).min(TimeSpan::from_ticks(item.duration.ticks() / 2));
        item.played_at.set(Some(plus(now, -elapsed)));
        item.scheduled_at.set(Some(plus(now, -elapsed - seconds(12))));
        deck.position.set(elapsed);
        vm.current.set(Some(item));
        vm.remaining.set(deck.remaining());
        vm.offset.set(seconds(12));
    }
    vm.load_next_into_free_deck();
    vm.recompute_backtiming();
}

/// Cartoucheur de demonstration : 2 pages 4x3, les fichiers distribues en boucle s'il y en a.
pub fn demo_cartwall_layout(files: &[String]) -> CartwallLayout {
    const JINGLES: [(&str, &str); 11] = [
        ("ID station", "#C9A227"),
        ("Sweeper été", "#C9A227"),
        ("Rire", "#7A8A99"),
        ("Applaudissements", "#7A8A99"),
        ("Météo", "#38B2AC"),
        ("Trafic", "#38B2AC"),
        ("Klaxon", "#C9A227"),
        ("Top horaire", "#C9A227"),
        ("Bed news", "#7A8A99"),
        ("Jingle court", "#C9A227"),
        ("Stinger", "#C9A227"),
    ];
    let file = |i: usize| (!files.is_empty()).then(|| files[i % files.len()].clone());
    let mut layout = CartwallLayout::with_pages(2, 4, 3);
    layout.pages[0].name = "JINGLES".to_owned();
    layout.pages[1].name = "PUBS".to_owned();
    for (i, (label, color)) in JINGLES.into_iter().enumerate() {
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
            color: "#D95F8B".to_owned(),
            file_path: file(i + 3),
            fade_out_ms: 1000,
            kind: ItemKind::Ad,
            ..CartCell::empty(i as i32)
        });
    }
    layout
}
