//! Ce qu'une session garde quand le code est redemandé. Les autres tests de `SessionRulesTests` portent sur `SessionService` (serveur) : ils se portent avec lui.

use radio_contracts::*;

use crate::permission_catalog_tests::{allow, at, deny};

#[test]
fn while_the_code_is_due_a_session_keeps_exactly_its_reads_station_by_station_never_more() {
    let (a, b) = (Some("A"), Some("B"));
    let access = AccountAccess::new(
        true,
        false,
        vec![
            allow("antenne.*"),
            allow("mediatheque.*"),
            allow(perm::COMPTES_VOIR),
            at("B", deny(perm::MEDIATHEQUE_ECOUTER)),
            at("A", allow(perm::CARTWALL_VOIR)),
        ],
    );
    let kept = access.within(perm::KEPT_WHILE_CODE_DUE);
    assert!(kept.can(perm::ANTENNE_VOIR, a));
    assert!(kept.can(perm::MEDIATHEQUE_ECOUTER, a));
    assert!(!kept.can(perm::MEDIATHEQUE_ECOUTER, b), "un refus par station reste un refus");
    assert!(kept.can(perm::CARTWALL_VOIR, a), "un droit par station reste sur sa station");
    assert!(!kept.can(perm::CARTWALL_VOIR, b));
    assert!(!kept.can(perm::PROGRAMMATION_VOIR, a), "jamais plus que le compte");
    assert!(!kept.can(perm::ANTENNE_PILOTER, a), "aucune écriture");
    assert!(
        !kept.can(perm::ANTENNE_STUDIO, a),
        "prendre l'antenne attend le code ; celle qu'il tient continue par son bail"
    );
    assert!(!kept.can(perm::MEDIATHEQUE_AJOUTER, a));
    assert!(!kept.can(perm::COMPTES_VOIR, None));
    assert!(kept.can_see_station("A"), "la station reste visible");
    assert_ne!(
        kept.fingerprint(),
        access.fingerprint(),
        "un poste relié l'apprend par son WebSocket"
    );

    let within = |access: AccountAccess| access.within(perm::KEPT_WHILE_CODE_DUE);
    let superuser = within(AccountAccess::SUPER);
    assert!(!superuser.is_super_admin);
    assert!(superuser.can(perm::ANTENNE_VOIR, Some("Z")));
    assert!(!superuser.can(perm::ANTENNE_PILOTER, Some("Z")), "super administrateur compris");
    assert!(!within(AccountAccess::NONE).can(perm::ANTENNE_VOIR, a));
    assert!(
        !within(AccountAccess::new(false, true, Vec::new())).can(perm::ANTENNE_VOIR, a),
        "compte désactivé"
    );
}

#[test]
fn kept_reads_are_reads_only() {
    let kept = perm::KEPT_WHILE_CODE_DUE;
    assert!(kept.iter().all(|p| p.ends_with(".voir") || p.ends_with(".ecouter")));
    assert!(!kept.contains(&perm::ANTENNE_STUDIO) && !kept.contains(&perm::PIGES_ECOUTER));
}

#[test]
fn the_screen_says_the_delay_in_words() {
    for (minutes, words) in [
        (120, "toutes les 2 heures"),
        (60, "toutes les heures"),
        (90, "toutes les 90 minutes"),
    ] {
        assert_eq!(totp_guide::every(minutes), words);
        let intro = totp_guide::reverify_intro(Some(minutes));
        assert!(intro.contains(words) && intro.contains("L'antenne continue"));
        assert!(!totp_guide::reverify_intro(None).contains("toutes les"));
    }
}
