//! Fabriques de candidats, horloges et bibliotheques synthetiques pour les tests de programmation (`SchedulingTestData`).
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;

use radio_automation::air_time;
use radio_contracts::{
    ClockDto, ClockSlotDto, ClockSlotKind, ConflictSeverity, CuePointsDto, DateTime, GridAssignmentDto, ItemKind, PickSourceDto, TimeZone,
    clock_conditions,
};
use radio_server_core::grid_time::find_time_zone;
use radio_server_core::scheduling::DotnetRandom;
use radio_server_core::scheduling::catalog::{Candidate, CandidateKeys, MediaCatalog, keys};
use radio_server_core::scheduling::log_generator::{FILL_EARLY_MS, FILL_LATE_MS, GenerationContext, HourPlan, HourRequest, LogGenerator};
use radio_server_core::scheduling::screen_reservation::ScreenBreak;
use radio_server_core::scheduling::separation_index::SeparationIndex;
use radio_server_data::{
    Category, CategoryRule, Clock, ClockSlot, ClockSlotBranch, MusicTemplate, MusicTemplateSlot, PickSource, RadioDb, RotationRules,
};
use sha2::{Digest as _, Sha256};

/// lundi 21/09/2026 12:00 Paris
pub fn t0() -> DateTime {
    DateTime::utc(2026, 9, 21, 10, 0, 0)
}

pub fn paris() -> TimeZone {
    find_time_zone(Some("Europe/Paris"))
}

/// Change une valeur au passage : `with(cand(…), |c| c.energy = Some(3))`.
pub fn with<T>(mut value: T, change: impl FnOnce(&mut T)) -> T {
    change(&mut value);
    value
}

/// Titre musical de la categorie 1, sans album ni energie.
pub fn cand(id: i64, artist: &str, title: &str, seconds: i32) -> Candidate {
    let ms = seconds * 1000;
    let path = format!("/m/{id}.flac");
    let cues = CuePointsDto {
        cue_out_ms: Some(ms),
        ..Default::default()
    };
    with(Candidate::default(), |c| {
        c.id = id;
        c.title = title.into();
        c.artist = artist.into();
        c.keys = CandidateKeys::new(
            id,
            &keys::title(Some(artist), Some(title)),
            &keys::artist(Some(artist)),
            &keys::album(Some(artist), None),
        );
        c.duration_ms = ms;
        c.air_length_ms = air_time::line_ms(ItemKind::Music, Some(&path), &cues, ms);
        c.file_path = path;
        c.cues = cues;
        c.category_id = Some(1);
    })
}

/// Pose l'album et sa cle de separation.
pub fn album(c: &mut Candidate, album: &str) {
    c.album = Some(album.into());
    c.keys.album = SeparationIndex::album_key(&keys::album(Some(&c.artist), Some(album)));
}

/// Pose le type et recalcule le temps d'antenne.
pub fn kind(c: &mut Candidate, kind: ItemKind) {
    c.kind = kind;
    c.air_length_ms = air_time::line_ms(kind, Some(&c.file_path), &c.cues, c.duration_ms);
}

/// Bibliotheque : n titres repartis sur `artists` artistes, durees 180-240 s, categorie 1, energie 1..10 cyclique.
pub fn library(n: i32, artists: i32) -> Vec<Candidate> {
    library_of(n, artists, 1, 1)
}

pub fn library_of(n: i32, artists: i32, category: i32, first_id: i64) -> Vec<Candidate> {
    let one = |i: i32| {
        let c = cand(
            first_id + i64::from(i),
            &format!("Artiste {:03}", i % artists),
            &format!("Titre {i:04}"),
            180 + (i * 7) % 61,
        );
        with(c, |c| {
            album(c, &format!("Album {}", i / 12));
            c.energy = Some(1 + i % 10);
            c.category_id = Some(category);
            c.year = Some(1980 + i % 45);
        })
    };
    (0..n).map(one).collect()
}

/// Regles de test : artiste 60, titre et piste 180, album 30, fenetre 15 %, tolerance 30 s, budget de penalite 0 = regles dures.
pub fn rules() -> RotationRules {
    RotationRules {
        station_id: 1,
        ..rules_of(60, 180, 30)
    }
}

/// La separation piste suit le titre.
pub fn rules_of(artist: i32, title: i32, album: i32) -> RotationRules {
    RotationRules {
        station_id: 1,
        artist_separation_min: artist,
        title_separation_min: title,
        album_separation_min: album,
        no_consecutive_slow: true,
        random_window_percent: 15,
        hour_tolerance_sec: 30,
        track_separation_min: title,
        max_penalty: 0,
        ..Default::default()
    }
}

/// Source : une categorie.
pub fn src(category: i32) -> PickSource {
    PickSource {
        category_id: Some(category),
        ..Default::default()
    }
}

fn slot(pos: i32, kind: ClockSlotKind) -> ClockSlot {
    ClockSlot {
        id: 100 + pos,
        position: pos,
        kind,
        ..Default::default()
    }
}

/// `timing` : 1 heure fixe, 2 souple.
pub fn marker(pos: i32, offset_ms: i32, timing: i32) -> ClockSlot {
    ClockSlot {
        offset_ms,
        timing,
        ..slot(pos, ClockSlotKind::Marker)
    }
}

pub fn item_slot(pos: i32, media_id: i64, label: Option<&str>) -> ClockSlot {
    ClockSlot {
        media_item_id: Some(media_id),
        label: label.map(str::to_owned),
        ..slot(pos, ClockSlotKind::Item)
    }
}

pub fn pick(pos: i32, source: PickSource, label: Option<&str>) -> ClockSlot {
    ClockSlot {
        source,
        label: label.map(str::to_owned),
        ..slot(pos, ClockSlotKind::Pick)
    }
}

pub fn fill(pos: i32, source: PickSource) -> ClockSlot {
    ClockSlot {
        source,
        ..slot(pos, ClockSlotKind::Fill)
    }
}

pub fn fill_until(pos: i32, source: PickSource, until_ms: i32) -> ClockSlot {
    ClockSlot {
        fill_until_ms: Some(until_ms),
        ..fill(pos, source)
    }
}

pub fn ad_break(pos: i32, label: Option<&str>, max_items: Option<i32>) -> ClockSlot {
    ClockSlot {
        label: label.map(str::to_owned),
        max_items,
        ..slot(pos, ClockSlotKind::AdBreak)
    }
}

pub fn template_slot(pos: i32, template_id: i32) -> ClockSlot {
    ClockSlot {
        music_template_id: Some(template_id),
        ..slot(pos, ClockSlotKind::Template)
    }
}

/// Creneau Template sans sequence propre : celle de la case de grille, bloc donne.
pub fn grid_template(pos: i32, block: i32) -> ClockSlot {
    ClockSlot {
        block,
        ..slot(pos, ClockSlotKind::Template)
    }
}

/// Remplissage sur la sequence de la grille (source vide), bloc donne.
pub fn grid_fill(pos: i32, block: i32, until_ms: Option<i32>) -> ClockSlot {
    ClockSlot {
        block,
        fill_until_ms: until_ms,
        ..slot(pos, ClockSlotKind::Fill)
    }
}

/// Lundi a vendredi (bit n = jour n, dimanche 0).
pub const WEEK_DAYS: i32 = 0b011_1110;

/// Creneau Condition (contrat 1.30) : ses cas dans l'ordre donne.
pub fn condition(pos: i32, cases: impl IntoIterator<Item = ClockSlotBranch>) -> ClockSlot {
    let branches = cases.into_iter().zip(0..).map(|(c, position)| ClockSlotBranch { position, ..c });
    ClockSlot {
        branches: branches.collect(),
        ..slot(pos, ClockSlotKind::Condition)
    }
}

/// Contenu d'un cas : rien, un element fixe, ou un titre tire dans une source.
#[derive(Clone)]
pub enum Case {
    Nothing,
    Item(i64),
    Pick(PickSource),
}

/// Un cas : jours, plage en minutes du jour, puis son contenu.
pub fn when(days_mask: i32, from_minute: i32, to_minute: i32, content: Case) -> ClockSlotBranch {
    let (kind, media_item_id, source) = match content {
        Case::Nothing => (None, None, PickSource::default()),
        Case::Item(id) => (Some(ClockSlotKind::Item), Some(id), PickSource::default()),
        Case::Pick(source) => (Some(ClockSlotKind::Pick), None, source),
    };
    ClockSlotBranch {
        days_mask,
        from_minute,
        to_minute,
        kind,
        media_item_id,
        source,
        ..Default::default()
    }
}

/// Le cas « Sinon » : tous les jours, toute la journee.
pub fn otherwise(content: Case) -> ClockSlotBranch {
    when(clock_conditions::ALL_DAYS, 0, clock_conditions::DAY_MINUTES, content)
}

pub fn clock(code: &str, slots: Vec<ClockSlot>) -> Arc<Clock> {
    Arc::new(Clock {
        id: 1,
        station_id: 1,
        code: code.into(),
        name: code.into(),
        slots,
        ..Default::default()
    })
}

/// Horloge standard : heure fixe :00, jingle, remplissage, repere souple :20, jingle, remplissage, repere souple :40, jingle, remplissage.
pub fn standard_clock(jingle_id: i64, music: &PickSource) -> Arc<Clock> {
    let part = |pos: i32, offset: i32, timing: i32| {
        [
            marker(pos, offset, timing),
            item_slot(pos + 1, jingle_id, Some("Jingle")),
            fill(pos + 2, music.clone()),
        ]
    };
    clock("STD", [part(0, 0, 1), part(3, 20 * 60_000, 2), part(6, 40 * 60_000, 2)].concat())
}

/// Sequence musicale : une source par ligne, bloc 1.
pub fn music_template(id: i32, code: &str, sources: impl IntoIterator<Item = PickSource>) -> Arc<MusicTemplate> {
    let slots = sources.into_iter().zip(0..).map(|(source, position)| MusicTemplateSlot {
        position,
        source,
        ..Default::default()
    });
    Arc::new(MusicTemplate {
        id,
        station_id: 1,
        code: code.into(),
        name: code.into(),
        slots: slots.collect(),
        ..Default::default()
    })
}

pub fn templates(list: impl IntoIterator<Item = Arc<MusicTemplate>>) -> HashMap<i32, Arc<MusicTemplate>> {
    list.into_iter().map(|t| (t.id, t)).collect()
}

/// Des candidats partages : ils servent a plusieurs catalogues.
pub fn shared(items: impl IntoIterator<Item = Candidate>) -> Vec<Arc<Candidate>> {
    items.into_iter().map(Arc::new).collect()
}

pub fn catalog(items: impl IntoIterator<Item: Into<Arc<Candidate>>>) -> MediaCatalog {
    MediaCatalog::new(items.into_iter().map(Into::into))
}

/// Contexte de generation a Paris, graine 42 : les autres champs se changent ensuite ([`with`]).
pub fn context(items: impl IntoIterator<Item: Into<Arc<Candidate>>>, rules: RotationRules) -> GenerationContext {
    context_on(catalog(items), rules)
}

pub fn context_on(catalog: MediaCatalog, rules: RotationRules) -> GenerationContext {
    with(GenerationContext::new(catalog, SeparationIndex::new(), rules), |c| {
        c.rng = DotnetRandom::new(42);
        c.time_zone = paris();
    })
}

/// Une heure de la liste principale, sans sequence de grille.
pub fn generate(generator: &mut LogGenerator, hour: DateTime, clock: &Arc<Clock>) -> HourPlan {
    generator.generate_hour(HourRequest {
        hour_start_utc: hour,
        clock: Some(clock.clone()),
        ..Default::default()
    })
}

/// Jingle de la categorie 3, sans artiste.
pub fn jingle(id: i64, title: &str, seconds: i32) -> Candidate {
    with(cand(id, "", title, seconds), |c| {
        kind(c, ItemKind::Jingle);
        c.category_id = Some(3);
    })
}

/// Donne au creneau une heure fixe (1) ou souple (2).
pub fn timed(slot: ClockSlot, timing: i32, offset_ms: i32) -> ClockSlot {
    ClockSlot { timing, offset_ms, ..slot }
}

pub fn labelled(slot: ClockSlot, label: &str) -> ClockSlot {
    ClockSlot {
        label: Some(label.into()),
        ..slot
    }
}

/// Separation titre et piste d'une categorie, prete pour `category_rules`.
pub fn category_rule(category_id: i32, minutes: i32) -> (i32, CategoryRule) {
    let rule = CategoryRule {
        category_id,
        title_separation_min: Some(minutes),
        track_separation_min: Some(minutes),
        ..Default::default()
    };
    (category_id, rule)
}

/// Ecran reserve dans une heure principale (position Next).
pub fn screen_break(log_list_id: i32, code: &str, name: &str, minute: i32, length_ms: i32) -> ScreenBreak {
    ScreenBreak {
        log_list_id,
        code: code.into(),
        name: name.into(),
        offset_ms: minute * 60_000,
        length_ms,
        ..Default::default()
    }
}

/// Fenetre de fin d'un remplissage : au plus 5 s avant, 10 s apres.
pub fn in_window(delta_ms: i32) -> bool {
    (-FILL_EARLY_MS..=FILL_LATE_MS).contains(&delta_ms.into())
}

/// Elements qu'une source peut tirer, par identifiant.
pub fn matching(catalog: &mut MediaCatalog, source: &PickSource) -> Vec<i64> {
    let mut ids: Vec<i64> = catalog.matching(source).map(|c| c.id).collect();
    ids.sort_unstable();
    ids
}

/// Avertissements et erreurs d'une heure, pour un message d'assertion lisible.
pub fn problems(plan: &HourPlan) -> Vec<String> {
    let serious = plan.conflicts.iter().filter(|c| c.severity != ConflictSeverity::Info);
    serious.map(|c| format!("{} {}", c.kind, c.message)).collect()
}

/// L'heure est pleine et sans reproche.
#[track_caller]
pub fn assert_full(plan: &HourPlan) {
    assert_eq!(problems(plan), Vec::<String>::new());
    assert!(
        in_window(plan.delta_ms),
        "l'heure finit dans la fenetre du remplissage : {} ms",
        plan.delta_ms
    );
}

/// Empreinte d'un texte (SHA-256, hexadecimal majuscule).
pub fn fingerprint(text: &str) -> String {
    Sha256::digest(text).iter().map(|b| format!("{b:02X}")).collect()
}

/// Categorie d'une station de test, avec son type.
pub async fn kind_category(db: &RadioDb, station_id: i32, code: &str, name: &str, kind: ItemKind, parent_id: Option<i32>) -> i32 {
    let mut category = Category {
        station_id,
        code: code.into(),
        name: name.into(),
        kind,
        parent_id,
        ..Default::default()
    };
    db.context().add(&mut category).await.unwrap();
    category.id
}

/// La meme horloge sur les 168 heures de la grille.
pub fn every_hour(clock_id: i32) -> Vec<GridAssignmentDto> {
    let cell = |i| GridAssignmentDto {
        day_of_week: i / 24,
        hour: i % 24,
        clock_id,
        ..Default::default()
    };
    (0..7 * 24).map(cell).collect()
}

/// Source d'un creneau enregistre : une categorie.
pub fn src_dto(category_id: i32) -> PickSourceDto {
    PickSourceDto {
        category_id: Some(category_id),
        ..Default::default()
    }
}

/// Creneaux d'une horloge a enregistrer : les positions suivent l'ordre.
pub fn clock_dto(station_id: i32, code: &str, name: &str, slots: Vec<ClockSlotDto>) -> ClockDto {
    ClockDto {
        station_id,
        code: code.into(),
        name: name.into(),
        slots: slots
            .into_iter()
            .zip(0..)
            .map(|(s, position)| ClockSlotDto { position, ..s })
            .collect(),
        ..Default::default()
    }
}
