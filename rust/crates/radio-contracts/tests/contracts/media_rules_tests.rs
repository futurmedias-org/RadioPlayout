//! Règles de la médiathèque : les tests de `MediaMoveTests` et de `MediaSecondaryCategoryTests` qui ne touchent ni base ni fichier.

use radio_contracts::*;

#[test]
fn nature_follows_the_category_only_between_comparable_natures() {
    use ItemKind::*;
    for (current, category, expected) in [
        (Music, Jingle, Jingle),
        (Jingle, Music, Music),
        (Id, Jingle, Id),
        (Sweeper, Id, Sweeper),
        (Music, Other, Music),
        (Music, Stream, Music),
        (Music, Command, Music),
        (Music, Voicetrack, Music),
        (Stream, Music, Stream),
        (Command, Music, Command),
        (Voicetrack, Music, Voicetrack),
    ] {
        assert_eq!(
            media_move_rules::kind_after_move(current, category),
            expected,
            "{current} vers {category}"
        );
    }
}

#[test]
fn the_shared_rule_finds_a_destination_inside_the_folder() {
    use virtual_folder_move_rules::is_inside_itself;
    let parent = |id| match id {
        2 => Some(1),
        3 => Some(2),
        _ => None,
    };
    assert!(is_inside_itself(1, Some(3), parent));
    assert!(is_inside_itself(1, Some(1), parent));
    assert!(!is_inside_itself(2, Some(4), parent));
    assert!(!is_inside_itself(2, None, parent));
    let endless = |id| Some(if id == 5 { 6 } else { 5 });
    assert!(!is_inside_itself(1, Some(5), endless), "une boucle en base n'arrete pas le serveur");
}

#[test]
fn only_items_of_a_matching_nature_can_also_belong() {
    use ItemKind::*;
    for (item, category, expected) in [
        (Music, Music, true),
        (Music, Jingle, false),
        (Jingle, Sweeper, true),
        (Jingle, Music, false),
        (Ad, Ad, true),
        (Music, Other, false),
        (Stream, Music, false),
        (Voicetrack, Music, false),
        (Command, Command, false),
    ] {
        assert_eq!(
            media_category_rules::can_also_belong(item, category),
            expected,
            "{item} dans {category}"
        );
    }
}

#[test]
fn summary_reads_like_a_sentence() {
    use media_category_rules::{REFUSED_KIND, summary};
    let result = |changed, unchanged, refused| MediaCategoryMembershipResultDto {
        changed,
        unchanged,
        refused,
        ..Default::default()
    };
    assert_eq!(
        summary(&result(1, 0, vec![]), "Danse", false, Some("A — T")),
        "« A — T » ajouté aussi à « Danse »"
    );
    assert_eq!(
        summary(&result(3, 1, vec![]), "Danse", true, None),
        "3 éléments retirés de « Danse » · 1 n'y était pas"
    );
    let refused = MediaCategoryRefusalDto {
        id: 1,
        label: "A — T".into(),
        reason: REFUSED_KIND.into(),
    };
    assert_eq!(
        summary(&result(0, 0, vec![refused]), "Danse", false, Some("A — T")),
        "Rien n'a été ajouté à « Danse » · « A — T » n'est pas de la même nature que cette catégorie."
    );
}
