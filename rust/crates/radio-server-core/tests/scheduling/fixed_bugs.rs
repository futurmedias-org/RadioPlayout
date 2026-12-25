//! Defauts de la version C# corriges ici, et un comportement garde expres. Les autres corrections ont leur test a cote de ceux de leur sujet.

use radio_contracts::LogListDto;
use radio_server_data::PickSource;

use super::data::{catalog, clock, context, fill, generate, kind, library, rules, src, t0, with};
use super::library_station::{LibraryStation, core};
use crate::common::invalid;
use radio_contracts::ItemKind;
use radio_server_core::scheduling::log_generator::LogGenerator;

/// Un remplissage sans maximum sur une categorie d'elements sans duree : le C# boucle sans fin (la generation ne rend jamais la main).
#[test]
fn a_fill_on_items_without_duration_ends() {
    let items = library(3, 3).into_iter().map(|c| {
        with(c, |c| {
            c.duration_ms = 0;
            c.cues.cue_out_ms = None;
            kind(c, ItemKind::Music);
        })
    });
    let mut generator = LogGenerator::new(context(items, rules()));
    let plan = generate(&mut generator, t0(), &clock("VIDE", vec![fill(0, src(1))]));
    assert!(plan.entries.len() <= 200, "{} lignes", plan.entries.len());
    assert!(!plan.conflicts.is_empty(), "l'heure vide est signalee");
}

/// Le C# compare le code tel qu'il est tape puis l'enregistre sans espaces et en capitales : « main » entoure d'espaces creait une seconde liste MAIN, et « ecran15 » echouait
/// sur l'unicite au lieu de modifier ECRAN15.
#[tokio::test]
async fn a_list_code_is_compared_as_it_is_stored() {
    let st = LibraryStation::empty().await;
    let svc = st.service();
    let named = |code: &str, name: &str| LogListDto {
        station_id: st.id,
        code: code.into(),
        name: name.into(),
        ..Default::default()
    };
    let refusal = invalid(core(svc.save_list(&named(" main ", "Fausse principale")).await.map_err(Into::into)));
    assert_eq!(refusal, "La liste principale ne se modifie pas.");
    let first = svc.save_list(&named("ECRAN15", "Écran")).await.unwrap();
    let again = svc.save_list(&named(" ecran15", "Écran de 15")).await.unwrap();
    assert_eq!((again.id, again.name.as_str()), (first.id, "Écran de 15"));
}

/// Garde tel quel : deux sources qui s'ecrivent pareil partagent la taille du bassin de la premiere demandee, comme dans le C# (la fenetre du tirage en depend).
#[test]
fn a_genre_and_a_mood_written_alike_share_their_pool_size() {
    let items = library(10, 10).into_iter().enumerate().map(|(i, c)| {
        with(c, |c| {
            c.genre = Some(if i < 4 { "Pop" } else { "Rock" }.into());
            c.mood = Some(if i < 7 { "Pop" } else { "Calme" }.into());
        })
    });
    let mut catalog = catalog(items);
    let genre = PickSource {
        genre: Some("Pop".into()),
        ..Default::default()
    };
    let mood = PickSource {
        mood: Some("Pop".into()),
        ..Default::default()
    };
    assert_eq!((catalog.pool_size(&genre), catalog.pool_size(&mood)), (4, 4));
    assert_eq!(catalog.matching(&mood).count(), 7);
}
