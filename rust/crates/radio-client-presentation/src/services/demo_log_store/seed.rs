//! Donnees de depart : titres du pool, horloges, grille avec rotations, exceptions, listes separees, sequences, campagnes.

use std::collections::BTreeMap;

use chrono::{Days, NaiveDate};
use indexmap::IndexMap;
use radio_contracts::time::day_of_week;
use radio_contracts::{
    AdCampaignDto, AdCampaignSlotDto, CategoryDto, CategoryRuleDto, ClockDto, ClockSlotBranchDto, ClockSlotDto, ClockSlotKind,
    GridExceptionDto, ItemKind, LogListDto, MusicTemplateDto, MusicTemplateSlotDto, PickSourceDto, RotationRulesDto, clock_conditions,
    grid_rotation,
};

use super::Grid;
use crate::support::owned;

/// Libelles des emplacements voice track de l'horloge STD.
pub(super) const VT_OPENING: &str = "VT après l'ouverture";
pub(super) const VT_AFTER_SCREEN: &str = "VT retour d'écran";

#[derive(Debug, Clone, Copy)]
pub(super) struct Title {
    pub artist: &'static str,
    pub title: &'static str,
    pub seconds: i32,
}

const fn t(artist: &'static str, title: &'static str, seconds: i32) -> Title {
    Title { artist, title, seconds }
}

pub(super) const POOL: [Title; 40] = [
    t("Angèle", "Bruxelles je t'aime", 203),
    t("Stromae", "Alors on danse", 207),
    t("Daft Punk", "Get Lucky", 248),
    t("Clara Luciani", "La grenade", 195),
    t("Dua Lipa", "Levitating", 203),
    t("Indochine", "L'aventurier", 220),
    t("Zaz", "Je veux", 214),
    t("The Weeknd", "Blinding Lights", 200),
    t("Aya Nakamura", "Djadja", 172),
    t("Christine and the Queens", "Tilted", 226),
    t("Julien Doré", "Coco Câline", 214),
    t("Vianney", "Je m'en vais", 199),
    t("Louane", "Avenir", 187),
    t("Orelsan", "La quête", 231),
    t("Pomme", "On brûlera", 208),
    t("Eddy de Pretto", "Fête de trop", 205),
    t("Soprano", "Cosmo", 213),
    t("M", "Je dis aime", 240),
    t("Téléphone", "Un autre monde", 262),
    t("Mylène Farmer", "Désenchantée", 315),
    t("Céline Dion", "Pour que tu m'aimes encore", 255),
    t("Jean-Jacques Goldman", "Encore un matin", 246),
    t("Calogero", "En apesanteur", 233),
    t("Francis Cabrel", "Je l'aime à mourir", 216),
    t("Ed Sheeran", "Shape of You", 233),
    t("Coldplay", "Viva la Vida", 242),
    t("Adele", "Rolling in the Deep", 228),
    t("Bruno Mars", "Uptown Funk", 270),
    t("Billie Eilish", "Bad Guy", 194),
    t("Harry Styles", "As It Was", 167),
    t("Imagine Dragons", "Believer", 204),
    t("Sia", "Chandelier", 216),
    t("Kendji Girac", "Andalouse", 199),
    t("Amir", "J'ai cherché", 199),
    t("Slimane", "Mon amour", 190),
    t("Gims", "Bella", 220),
    t("Jain", "Come", 186),
    t("Feu! Chatterton", "Un monde nouveau", 258),
    t("La Femme", "Sur la planche", 209),
    t("Phoenix", "1901", 193),
];

pub(super) fn lists() -> Vec<LogListDto> {
    let screen = |id, code: &str, name: &str, minute, target_ms| LogListDto {
        id,
        station_id: 1,
        code: code.to_owned(),
        name: name.to_owned(),
        insert_offset_min: Some(minute),
        sort_order: id,
        target_ms: Some(target_ms),
    };
    vec![
        LogListDto::main(1),
        screen(1, "PUB15", "Écran pub H15", 15, 95_000),
        screen(2, "PUB45", "Écran pub H45", 45, 80_000),
    ]
}

fn category_source(id: i32) -> PickSourceDto {
    PickSourceDto {
        category_id: Some(id),
        ..Default::default()
    }
}

fn slot(id: i32, position: i32, kind: ClockSlotKind, label: &str) -> ClockSlotDto {
    ClockSlotDto {
        id,
        position,
        kind,
        label: owned(label),
        ..Default::default()
    }
}

fn item(id: i32, position: i32, label: &str, media: i64) -> ClockSlotDto {
    ClockSlotDto {
        media_item_id: Some(media),
        ..slot(id, position, ClockSlotKind::Item, label)
    }
}

fn pick(id: i32, position: i32, label: &str, category: i32) -> ClockSlotDto {
    ClockSlotDto {
        source: category_source(category),
        ..slot(id, position, ClockSlotKind::Pick, label)
    }
}

fn voice(id: i32, position: i32, label: &str, duration_ms: Option<i32>) -> ClockSlotDto {
    ClockSlotDto {
        duration_ms,
        ..slot(id, position, ClockSlotKind::VoiceTrack, label)
    }
}

fn fill(id: i32, position: i32, label: &str, until_min: Option<i32>, block: i32) -> ClockSlotDto {
    ClockSlotDto {
        fill_until_ms: until_min.map(|m| m * 60_000),
        block,
        ..slot(id, position, ClockSlotKind::Fill, label)
    }
}

/// Ecran d'une liste, recopie dans l'heure a cette minute.
fn screen(id: i32, position: i32, label: &str, minute: i32, list: i32) -> ClockSlotDto {
    ClockSlotDto {
        offset_ms: minute * 60_000,
        timing: 1,
        log_list_id: Some(list),
        ..slot(id, position, ClockSlotKind::ListInsert, label)
    }
}

fn marker(id: i32, position: i32, label: &str, minute: i32) -> ClockSlotDto {
    ClockSlotDto {
        offset_ms: minute * 60_000,
        timing: 1,
        ..slot(id, position, ClockSlotKind::Marker, label)
    }
}

pub(super) fn clocks() -> Vec<ClockDto> {
    let clock = |id, code: &str, name: &str, color: &str, notes: Option<&str>, slots| ClockDto {
        id,
        station_id: 1,
        code: code.to_owned(),
        name: name.to_owned(),
        color: owned(color),
        notes: notes.map(str::to_owned),
        slots,
        log_list_id: 0,
    };
    let limited = |slot: ClockSlotDto, max| ClockSlotDto {
        max_items: Some(max),
        ..slot
    };
    let (saturday, sunday) = (1 << 6, 1 << 0);
    let branch = |days_mask, from, to, kind| ClockSlotBranchDto {
        days_mask,
        from_minute: from * 60,
        to_minute: to * 60,
        kind: Some(kind),
        ..Default::default()
    };
    vec![
        // Horloge standard : top horaire fixe, deux blocs musicaux, ecrans PUB15 et PUB45 recopies dans l'heure a 15:00 et 45:00, remplissage jusqu'a la fin ; deux
        // emplacements voice track, apres l'ouverture et au retour de l'ecran H45.
        clock(
            1,
            "STD",
            "Standard musique + habillage",
            "#4A90E2",
            Some("Horloge de journée"),
            vec![
                marker(1, 0, "Top horaire", 0),
                item(2, 1, "Jingle top horaire", 37),
                slot(3, 2, ClockSlotKind::Template, "Ouverture"),
                voice(24, 3, VT_OPENING, Some(20_000)),
                item(4, 4, "Jingle court", 38),
                fill(5, 5, "Bloc 1", Some(15), 1),
                screen(6, 6, "Écran pub H15", 15, 1),
                limited(slot(7, 7, ClockSlotKind::AutoHook, "Dans un instant"), 3),
                pick(8, 8, "Hit", 2),
                fill(9, 9, "Bloc 2", Some(45), 2),
                screen(10, 10, "Écran pub H45", 45, 2),
                voice(25, 11, VT_AFTER_SCREEN, Some(15_000)),
                fill(11, 12, "Fin d'heure", None, 1),
            ],
        ),
        clock(
            2,
            "MATIN",
            "Matinale (parole + hits)",
            "#E8A33D",
            None,
            vec![
                item(12, 0, "Jingle top horaire", 37),
                voice(26, 1, "Bonjour et météo", Some(30_000)),
                pick(13, 2, "Super hit", 1),
                pick(14, 3, "Hit", 2),
                fill(15, 4, "Jusqu'au flash", Some(30), 1),
                marker(16, 5, "Flash info", 30),
                voice(27, 6, "Après le flash", None),
                fill(17, 7, "Fin d'heure", None, 2),
            ],
        ),
        clock(
            3,
            "NUIT",
            "Nuit (gold, sans jingles)",
            "#6C5CE7",
            None,
            vec![ClockSlotDto {
                source: category_source(4),
                ..fill(18, 0, "Gold en boucle", None, 1)
            }],
        ),
        // Un creneau « Condition » (contrat 1.30) juge au top, apres le jingle : le week-end de 07:00 a 12:00 un sweeper precis, le dimanche soir de 20:00 a 02:00 (jusqu'au
        // lendemain) un habillage tire dans JINGLE, sinon rien.
        clock(
            4,
            "WEEKEND",
            "Week-end (mix long)",
            "#2ECC71",
            None,
            vec![
                item(19, 0, "Jingle top horaire", 37),
                ClockSlotDto {
                    branches: Some(vec![
                        ClockSlotBranchDto {
                            media_item_id: Some(41),
                            ..branch(saturday | sunday, 7, 12, ClockSlotKind::Item)
                        },
                        ClockSlotBranchDto {
                            source: Some(category_source(6)),
                            ..branch(sunday, 20, 2, ClockSlotKind::Pick)
                        },
                        clock_conditions::otherwise(None, None, None, None),
                    ]),
                    ..slot(28, 1, ClockSlotKind::Condition, "Habillage selon l'heure")
                },
                fill(20, 2, "Mix", None, 1),
            ],
        ),
        ClockDto {
            log_list_id: 1,
            ..clock(
                5,
                "PUB15",
                "Écran pub 15",
                "#E74C3C",
                None,
                vec![
                    item(21, 0, "Jingle pub", 38),
                    limited(slot(22, 1, ClockSlotKind::AdBreak, "Écran"), 6),
                    item(23, 2, "Jingle retour", 38),
                ],
            )
        },
    ]
}

/// Grille : week-end, nuit, matinale, journee ; un vendredi sur deux sans matinale ; l'ecran PUB15 le lundi.
pub(super) fn grid() -> Grid {
    let default = grid_rotation::DEFAULT.to_owned();
    let mut grid = IndexMap::new();
    for day in 0..7 {
        for hour in 0..24 {
            let cell = match (day, hour) {
                (0 | 6, _) => (4, Some(3)),
                (_, 0..6) => (3, Some(2)),
                (_, 6..10) => (2, Some(1)),
                _ => (1, Some(1)),
            };
            grid.insert((0, day, hour, default.clone()), cell);
        }
    }
    grid.extend((6..10).map(|hour| ((0, 5, hour, "w2of2".to_owned()), (1, Some(1)))));
    grid.extend((6..20).map(|hour| ((1, 1, hour, default.clone()), (5, None))));
    grid
}

pub(super) fn exceptions() -> Vec<GridExceptionDto> {
    vec![GridExceptionDto {
        id: 1,
        date: NaiveDate::from_ymd_opt(2026, 12, 25).unwrap_or_default(),
        clock_id: 4,
        note: owned("Noël : programme week-end"),
        ..Default::default()
    }]
}

pub(super) fn categories() -> Vec<CategoryDto> {
    use ItemKind as K;
    // Rangees par dossier, comme une station importee : decennies et genres imbriques, bruitages, pubs, une corbeille mise a part. L'arbre des onglets SÉQUENCES et HORLOGES
    // les montre repliees ; « Musique » cache les bruitages, les pubs et les jingles.
    [
        (1, "SUPERHIT", "Super hits", K::Music, Some("#E74C3C"), None),
        (2, "HIT", "Hits", K::Music, Some("#E8A33D"), None),
        (3, "RECURRENT", "Récurrents", K::Music, Some("#2ECC71"), None),
        (4, "GOLD", "Gold", K::Music, Some("#4A90E2"), None),
        (5, "NEW", "Nouveautés", K::Music, Some("#6C5CE7"), None),
        (6, "JINGLE", "Jingles", K::Jingle, None, None),
        (7, "DECENNIES", "Décennies", K::Music, Some("#94A3B8"), None),
        (8, "ANNEES80", "Années 80", K::Music, Some("#F472B6"), Some(7)),
        (9, "ANNEES90", "Années 90", K::Music, Some("#FB923C"), Some(7)),
        (10, "ANNEES2000", "Années 2000", K::Music, Some("#A3E635"), Some(7)),
        (11, "GENRES", "Genres", K::Music, Some("#94A3B8"), None),
        (12, "ELECTRO", "Électro", K::Music, Some("#22D3EE"), Some(11)),
        (13, "CLUB", "Club", K::Music, Some("#7C3AED"), Some(12)),
        (14, "DEEP", "Deep house", K::Music, Some("#0EA5E9"), Some(12)),
        (15, "POPFR", "Pop française", K::Music, Some("#F43F5E"), Some(11)),
        (16, "BRUITAGES", "Bruitages", K::Jingle, Some("#64748B"), None),
        (17, "AMBIANCES", "Ambiances", K::Jingle, Some("#64748B"), Some(16)),
        (18, "IMPACTS", "Impacts", K::Jingle, Some("#64748B"), Some(16)),
        (19, "PUB", "Pubs", K::Ad, Some("#EF4444"), None),
        (20, "CORBEILLE", "_Corbeille", K::Music, Some("#6B7280"), None),
    ]
    .map(|(id, code, name, kind, color, parent_id)| CategoryDto {
        id,
        station_id: 1,
        code: code.to_owned(),
        name: name.to_owned(),
        kind,
        color: color.map(str::to_owned),
        parent_id,
        delete_blockers: None,
    })
    .into()
}

/// Une suite de categories par bloc, comme les « musictemplates » de mAirList.
pub(super) fn templates() -> Vec<MusicTemplateDto> {
    let template = |id, code: &str, name: &str, notes: Option<&str>, first_slot: i32, picks: &[(i32, i32)]| MusicTemplateDto {
        id,
        station_id: 1,
        code: code.to_owned(),
        name: name.to_owned(),
        notes: notes.map(str::to_owned),
        slots: (0..)
            .zip(picks)
            .map(|(position, &(category, block))| MusicTemplateSlotDto {
                id: first_slot + position,
                position,
                label: None,
                source: category_source(category),
                block,
            })
            .collect(),
        delete_blockers: None,
    };
    vec![
        template(
            1,
            "JOURNEE",
            "Journée",
            Some("Hits en tête, gold en remplissage"),
            1,
            &[(1, 1), (2, 1), (5, 1), (2, 1), (3, 2), (4, 2), (2, 2)],
        ),
        template(2, "NUIT", "Nuit", Some("Gold et récurrents"), 8, &[(4, 1), (3, 1), (4, 1)]),
        template(3, "WEEKEND", "Week-end", None, 11, &[(2, 1), (4, 1), (1, 1), (3, 2)]),
    ]
}

pub(super) fn rules() -> RotationRulesDto {
    RotationRulesDto {
        artist_separation_min: 120,
        title_separation_min: 180,
        album_separation_min: 30,
        no_consecutive_slow: true,
        slow_energy_max: 3,
        random_window_percent: 15,
        hour_tolerance_sec: 30,
        track_separation_min: 180,
        ..Default::default()
    }
}

pub(super) fn category_rules() -> BTreeMap<i32, CategoryRuleDto> {
    let new = CategoryRuleDto {
        category_id: 5,
        artist_separation_min: Some(240),
        track_separation_min: Some(240),
        ..Default::default()
    };
    let gold = CategoryRuleDto {
        category_id: 4,
        track_separation_min: Some(300),
        ..Default::default()
    };
    let jingles = CategoryRuleDto {
        category_id: 6,
        title_separation_min: Some(0),
        artist_separation_min: Some(0),
        track_separation_min: Some(0),
        album_separation_min: Some(0),
        ..Default::default()
    };
    [new, gold, jingles].into_iter().map(|r| (r.category_id, r)).collect()
}

/// Spots de la mediatheque de demonstration, calees sur le lundi de la semaine.
pub(super) fn campaigns(today: NaiveDate) -> Vec<AdCampaignDto> {
    let monday = today - Days::new(((day_of_week(today) + 6) % 7) as u64);
    let slot = |day_of_week, hour, log_list_id, count| AdCampaignSlotDto {
        day_of_week,
        hour,
        log_list_id,
        count,
    };
    let garage = (1..=5).flat_map(|d| [7, 8, 12, 17, 18].map(|h| slot(d, h, 1, 1))).collect();
    let festival = (0..7).flat_map(|d| [9, 11, 13, 16, 19].map(|h| slot(d, h, 1, if h == 16 { 2 } else { 1 })));
    let festival = festival.chain([10, 15].map(|h| slot(6, h, 2, 1))).collect();
    vec![
        AdCampaignDto {
            id: 1,
            station_id: 1,
            name: "Garage du centre — révision".to_owned(),
            advertiser: owned("Garage du centre"),
            media_item_id: 2,
            start_date: monday,
            end_date: monday + Days::new(27),
            priority: 5,
            is_active: true,
            notes: owned("Contrat n° 2026-118"),
            slots: garage,
            media_title: owned("Spot Garage du centre"),
            media_duration_ms: Some(30_000),
        },
        AdCampaignDto {
            id: 2,
            station_id: 1,
            name: "Festival de l'été".to_owned(),
            advertiser: owned("Office de tourisme"),
            media_item_id: 3,
            start_date: monday + Days::new(7),
            end_date: monday + Days::new(48),
            priority: 2,
            is_active: true,
            notes: None,
            slots: festival,
            media_title: owned("Spot Festival de l'été"),
            media_duration_ms: Some(25_000),
        },
        AdCampaignDto {
            id: 3,
            station_id: 1,
            name: "Soldes d'hiver (terminée)".to_owned(),
            advertiser: owned("Galerie du Parc"),
            media_item_id: 2,
            start_date: monday - Days::new(60),
            end_date: monday - Days::new(30),
            priority: 1,
            is_active: false,
            notes: None,
            slots: vec![slot(1, 8, 1, 1)],
            media_title: owned("Spot Garage du centre"),
            media_duration_ms: Some(30_000),
        },
    ]
}
