//! Regles propres a une categorie : le droit vaut pour la station de l'adresse, la categorie d'une autre y est inconnue (le C# l'ecrivait quand meme).

use radio_contracts::{CategoryRuleDto, ItemKind};
use serde_json::json;

use crate::library_station::{LibraryStation, add_category_of, add_station_named};
use crate::{Desk, S};

#[tokio::test(flavor = "multi_thread")]
async fn a_category_of_another_station_is_unknown_here_and_its_rules_do_not_move() {
    let st = LibraryStation::empty().await;
    let other = add_station_named(st.db(), "AUTRE", "Autre radio").await;
    let theirs = add_category_of(st.db(), other, "AIL", ItemKind::Music).await;
    let desk = Desk::start(st.db()).await;
    let prog = desk.login("prog").await;
    let route = format!("{S}/rules/categories");
    let rule = |category: i32| json!({ "categoryId": category, "artistSeparationMin": 90 });

    let refused = prog.put(&route, rule(theirs)).await.refusal(400);
    assert_eq!(refused.detail, Some(format!("Catégorie #{theirs} inconnue")));
    let untouched = st.service().category_rules(other).await.unwrap();
    assert!(untouched.iter().all(|r| r.artist_separation_min.is_none()), "{untouched:?}");

    assert_eq!(prog.put(&route, rule(st.music)).await.status, 200);
    let mine: Vec<CategoryRuleDto> = prog.get(&route).await.dto();
    let mine: Vec<_> = mine.iter().map(|r| (r.category_id, r.artist_separation_min)).collect();
    assert_eq!(mine, [(st.music, Some(90))]);
    desk.stop().await;
}
