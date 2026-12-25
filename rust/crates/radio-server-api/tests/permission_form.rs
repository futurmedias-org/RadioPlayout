//! Le formulaire des droits d'un compte, seul : lire puis renvoyer garde les droits, et chaque choix ecrit ce qu'il dit. Portage de `Admin/AccountRightsPageTests.cs`.

use std::collections::HashMap;

use radio_contracts::{
    AccountAccess, PermissionCategory, PermissionRuleDto, PermissionScope, UserRole, legacy_roles, perm, permission_catalog,
};
use radio_server_api::admin::permission_form::{self, INHERIT, QUICK_CUSTOM, QUICK_NONE, StationName};

fn stations() -> Vec<StationName> {
    vec![("RADIO".into(), "Radio Une".into()), ("DEUX".into(), "Radio Deux".into())]
}

fn rule(pattern: &str, station: Option<&str>, deny: bool) -> PermissionRuleDto {
    PermissionRuleDto {
        pattern: pattern.into(),
        station: station.map(Into::into),
        deny,
    }
}

fn catalog() -> &'static [PermissionCategory] {
    permission_catalog::categories()
}

/// Ce qu'un navigateur renvoie du formulaire tel que rendu.
fn round_trip(rules: &[PermissionRuleDto], catalog: &[PermissionCategory]) -> Vec<PermissionRuleDto> {
    let blocks = permission_form::build(rules, catalog, &stations(), &AccountAccess::SUPER);
    let mut fields = HashMap::new();
    for category in blocks.iter().flat_map(|b| &b.categories) {
        fields.insert(category.field_name.clone(), category.quick);
        for row in &category.rows {
            fields.insert(row.field_name.clone(), row.state);
        }
    }
    permission_form::parse(|k| fields.get(k).copied(), rules, catalog, &stations())
}

fn sorted(mut rules: Vec<PermissionRuleDto>) -> Vec<PermissionRuleDto> {
    rules.sort_by_key(|r| (r.pattern.clone(), r.station.clone(), r.deny));
    rules
}

fn assert_same_rights(a: &[PermissionRuleDto], b: &[PermissionRuleDto]) {
    let (x, y) = (
        AccountAccess::new(true, false, a.to_vec()),
        AccountAccess::new(true, false, b.to_vec()),
    );
    for permission in permission_catalog::all() {
        for station in [None, Some("RADIO"), Some("DEUX"), Some("AUTRE")] {
            let code = &permission.code;
            assert_eq!(y.can(code, station), x.can(code, station), "{code} {station:?}");
        }
    }
}

#[test]
fn reading_and_sending_the_form_keeps_the_rights() {
    let list = |codes: &[&str]| codes.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>();
    let mut samples = Vec::new();
    for role in [UserRole::Observer, UserRole::Host, UserRole::Programmer, UserRole::Admin] {
        for stations in [None, Some(list(&["RADIO"])), Some(list(&["RADIO", "DEUX"]))] {
            samples.push(legacy_roles::rules(role, stations.as_deref()));
        }
    }
    samples.extend([
        vec![],
        vec![rule("antenne.*", None, false)],
        vec![rule("antenne.*", None, false), rule(perm::ANTENNE_FORCER, None, true)],
        vec![rule("antenne.*", None, false), rule("antenne.*", Some("DEUX"), true)],
        vec![rule("*", None, false)],
        vec![rule(perm::ANTENNE_VOIR, None, true), rule(perm::ANTENNE_VOIR, Some("RADIO"), false)],
        vec![rule("stations.*", Some("RADIO"), false)],
    ]);
    for rules in samples {
        let back = round_trip(&rules, catalog());
        assert_same_rights(&rules, &back);
        let normalized = permission_catalog::normalize(&back).unwrap();
        assert_eq!(sorted(normalized), sorted(back.clone()), "ce que le formulaire ecrit se relit");
        assert_same_rights(&back, &round_trip(&back, catalog()));
    }
}

#[test]
fn quick_choices_write_what_they_say() {
    let send = |fields: &[(&str, &'static str)]| {
        let value = |k: &str| fields.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
        permission_form::parse(value, &[], catalog(), &stations())
    };
    assert_eq!(send(&[("c|*|antenne", "all")]), [rule("antenne.*", None, false)]);
    assert_eq!(send(&[("c|*|antenne", "none")]), []);
    assert_eq!(send(&[("c|RADIO|antenne", "all")]), [rule("antenne.*", Some("RADIO"), false)]);
    assert_eq!(send(&[("c|RADIO|antenne", "none")]), [rule("antenne.*", Some("RADIO"), true)]);
    assert_eq!(send(&[("c|RADIO|antenne", "inherit")]), []);
    let custom = send(&[
        ("c|*|antenne", "custom"),
        ("p|*|antenne.voir", "allow"),
        ("p|*|antenne.forcer", "deny"),
        ("p|*|antenne.piloter", "inherit"),
    ]);
    let expected = vec![rule(perm::ANTENNE_VOIR, None, false), rule(perm::ANTENNE_FORCER, None, true)];
    assert_eq!(sorted(custom), sorted(expected));
    // Le detail ne compte que si le choix rapide est « personnalise ».
    assert_eq!(send(&[("c|*|antenne", "none"), ("p|*|antenne.voir", "allow")]), []);
}

#[test]
fn a_missing_field_keeps_the_previous_state_and_what_the_actor_lacks_is_greyed() {
    let radio = Some("RADIO");
    let rules = vec![rule(perm::ANTENNE_FORCER, radio, false), rule(perm::ANTENNE_VOIR, radio, false)];
    let held = vec![rule(perm::ANTENNE_VOIR, radio, false), rule(perm::ANTENNE_PILOTER, radio, false)];
    let blocks = permission_form::build(&rules, catalog(), &stations(), &AccountAccess::new(true, false, held));
    let of = |station: &str| {
        let block = blocks.iter().find(|b| b.station.as_deref() == Some(station)).unwrap();
        block.categories.iter().find(|c| c.category.code == "antenne").unwrap()
    };
    let can_allow = |code: &str| of("RADIO").rows.iter().find(|r| r.permission.code == code).unwrap().can_allow;
    assert!(can_allow(perm::ANTENNE_FORCER), "deja accorde : on peut le laisser");
    assert!(can_allow(perm::ANTENNE_PILOTER));
    assert!(!can_allow(perm::ANTENNE_HEURES), "pas detenu : grise");
    assert!(!of("RADIO").can_choose_all);
    assert!(of("DEUX").rows.iter().all(|r| !r.can_allow));
    // Le navigateur n'envoie pas un choix grise : l'etat precedent reste.
    let field = &of("RADIO").field_name;
    let back = permission_form::parse(|k| (k == field).then_some(QUICK_CUSTOM), &rules, catalog(), &stations());
    assert_eq!(sorted(back), sorted(rules));
}

#[test]
fn server_wide_permissions_have_no_place_in_a_station_block() {
    let blocks = permission_form::build(&[], catalog(), &stations(), &AccountAccess::SUPER);
    assert_eq!(blocks[0].station, None);
    assert!(blocks[0].categories.iter().all(|c| c.quick == QUICK_NONE));
    let radio = &blocks.iter().find(|b| b.station.as_deref() == Some("RADIO")).unwrap().categories;
    assert!(
        radio
            .iter()
            .all(|c| c.quick == INHERIT && !["comptes", "serveur"].contains(&c.category.code.as_str()))
    );
    assert!(
        radio
            .iter()
            .flat_map(|c| &c.rows)
            .all(|r| r.permission.scope == PermissionScope::Station)
    );
    let of_stations = radio.iter().find(|c| c.category.code == "stations").unwrap();
    assert!(of_stations.rows.iter().all(|r| r.permission.code != perm::STATIONS_CREER));
}

#[test]
fn a_rule_on_a_vanished_station_or_application_stays_visible_or_kept() {
    let rules = [
        rule(perm::ANTENNE_VOIR, Some("PARTIE"), false),
        rule("applications.ancien", None, false),
    ];
    let blocks = permission_form::build(&rules, catalog(), &stations(), &AccountAccess::SUPER);
    assert!(blocks.iter().any(|b| b.station.as_deref() == Some("PARTIE")));
    assert!(round_trip(&rules, catalog()).contains(&rules[1]));
    // Le joker des applications, sur un serveur qui en declare : il devient la categorie ; sinon il reste tel quel.
    let with_applications = permission_catalog::with_applications(&[("wiki", "Wiki")]);
    let joker = rule("applications.*", None, false);
    assert!(round_trip(std::slice::from_ref(&joker), &with_applications).contains(&joker));
    assert!(round_trip(std::slice::from_ref(&joker), catalog()).contains(&joker));
}
