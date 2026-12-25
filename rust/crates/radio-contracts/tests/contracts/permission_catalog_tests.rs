//! Le catalogue et l'evaluation des regles, sans serveur : refuse par defaut, refus prioritaire, jokers, portee par station, passage par les anciens roles, resume en francais.

use std::collections::BTreeSet;

use radio_contracts::*;

pub fn allow(pattern: &str) -> PermissionRuleDto {
    PermissionRuleDto {
        pattern: pattern.to_owned(),
        station: None,
        deny: false,
    }
}

pub fn deny(pattern: &str) -> PermissionRuleDto {
    PermissionRuleDto {
        deny: true,
        ..allow(pattern)
    }
}

/// La même règle, sur une station.
pub fn at(station: &str, rule: PermissionRuleDto) -> PermissionRuleDto {
    PermissionRuleDto {
        station: Some(station.to_owned()),
        ..rule
    }
}

pub fn rules(rules: &[PermissionRuleDto]) -> AccountAccess {
    AccountAccess::new(true, false, rules.to_vec())
}

fn texts(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

const NOBODY: &[&str] = &[];
const RADIO: Option<&str> = Some("RADIO");
const DEUX: Option<&str> = Some("DEUX");

#[test]
fn every_permission_is_unique_named_in_french_and_lives_in_its_category() {
    let codes: BTreeSet<&str> = permission_catalog::all().iter().map(|p| p.code.as_str()).collect();
    assert_eq!(codes.len(), permission_catalog::all().len());
    for category in permission_catalog::categories() {
        assert!(!category.label.trim().is_empty() && !category.help.trim().is_empty());
        for p in &category.permissions {
            let (family, action) = p.code.split_once('.').unwrap();
            assert_eq!(family, category.code);
            // Un code est stable et s'écrit dans les valeurs de déploiement.
            for part in [family, action] {
                assert!(
                    !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                    "{}",
                    p.code
                );
            }
            assert!(!p.label.trim().is_empty() && !p.help.trim().is_empty());
        }
    }
    // Tous les codes declares sont au catalogue, et inversement. Les constantes de `Perm` viennent du C# (`golden.rs` les compare à celles d'ici).
    let golden = include_str!("../golden/_constantes.txt");
    let declared: BTreeSet<&str> = golden
        .lines()
        .filter_map(|l| l.strip_prefix("Perm."))
        .filter(|l| !l.starts_with("Everything\t"))
        .filter_map(|l| l.split_once('\t')?.1.strip_prefix('"')?.strip_suffix('"'))
        .collect();
    assert_eq!(declared, codes);
}

#[test]
fn the_brief_distinctions_exist() {
    // Ecouter et telecharger une pige, modifier et supprimer un media, piloter et forcer l'antenne : des droits distincts.
    let codes = [
        perm::PIGES_ECOUTER,
        perm::PIGES_TELECHARGER,
        perm::MEDIATHEQUE_MODIFIER,
        perm::MEDIATHEQUE_SUPPRIMER,
        perm::ANTENNE_PILOTER,
        perm::ANTENNE_FORCER,
    ];
    assert_eq!(codes.iter().collect::<BTreeSet<_>>().len(), codes.len());
    assert!(codes.iter().all(|c| permission_catalog::find(c).is_some()));
}

#[test]
fn denied_by_default_and_a_disabled_account_has_nothing() {
    assert!(!rules(&[]).can(perm::ANTENNE_VOIR, RADIO));
    assert!(!rules(&[]).can_anywhere(perm::ANTENNE_VOIR));
    assert!(!rules(&[]).can_see_station("RADIO"));
    assert!(!AccountAccess::new(false, false, vec![allow("*")]).can(perm::ANTENNE_VOIR, RADIO));
    assert!(
        !AccountAccess::new(false, true, Vec::new()).can(perm::ANTENNE_VOIR, RADIO),
        "le drapeau ne sauve pas un compte désactivé"
    );
    assert!(!AccountAccess::NONE.can_everywhere(perm::ANTENNE_VOIR));
}

#[test]
fn exact_code_category_joker_and_everything_all_match() {
    assert!(rules(&[allow(perm::ANTENNE_VOIR)]).can(perm::ANTENNE_VOIR, RADIO));
    assert!(!rules(&[allow(perm::ANTENNE_VOIR)]).can(perm::ANTENNE_PILOTER, RADIO));
    assert!(rules(&[allow("antenne.*")]).can(perm::ANTENNE_FORCER, RADIO));
    assert!(!rules(&[allow("antenne.*")]).can(perm::MEDIATHEQUE_VOIR, RADIO));
    assert!(rules(&[allow("*")]).can(perm::COMPTES_VOIR, None));
    assert!(
        !permission_catalog::matches("antenne.*", "antennes.voir"),
        "le joker s'arrête au point"
    );
    assert!(permission_catalog::matches("applications.*", "applications.wiki"));
    assert!(!permission_catalog::matches("applications.wiki", "applications.wiki2"));
}

#[test]
fn an_explicit_refusal_wins_whatever_its_scope() {
    // Sur une station, le refus gagne sur l'autorisation de toutes les stations...
    let a = rules(&[allow("antenne.*"), at("DEUX", deny(perm::ANTENNE_FORCER))]);
    assert!(a.can(perm::ANTENNE_FORCER, RADIO));
    assert!(!a.can(perm::ANTENNE_FORCER, DEUX));
    assert!(
        !a.can(perm::ANTENNE_FORCER, Some("deux")),
        "le code de station ne dépend pas de la casse"
    );
    assert!(!a.can_everywhere(perm::ANTENNE_FORCER));
    assert!(a.can_anywhere(perm::ANTENNE_FORCER));
    // ... et le refus de toutes les stations gagne sur l'autorisation d'une station.
    let b = rules(&[at("RADIO", allow(perm::ANTENNE_VOIR)), deny(perm::ANTENNE_VOIR)]);
    assert!(!b.can(perm::ANTENNE_VOIR, RADIO));
    assert!(!b.can_anywhere(perm::ANTENNE_VOIR));
    // Un joker de refus, dans n'importe quel ordre.
    let see = at("RADIO", allow(perm::ANTENNE_VOIR));
    assert!(!rules(&[at("RADIO", deny("antenne.*")), see.clone()]).can(perm::ANTENNE_VOIR, RADIO));
    assert!(!rules(&[see, at("RADIO", deny("*"))]).can(perm::ANTENNE_VOIR, RADIO));
}

#[test]
fn a_rule_on_a_station_says_nothing_of_the_others() {
    let a = rules(&[at("RADIO", allow(perm::ANTENNE_VOIR))]);
    assert!(a.can(perm::ANTENNE_VOIR, RADIO));
    assert!(!a.can(perm::ANTENNE_VOIR, DEUX));
    assert!(
        !a.can(perm::ANTENNE_VOIR, None),
        "sans station, seules les règles de toutes les stations comptent"
    );
    assert!(!a.can_everywhere(perm::ANTENNE_VOIR));
    assert!(a.can_see_station("RADIO"));
    assert!(!a.can_see_station("DEUX"));
}

#[test]
fn a_super_administrator_bypasses_everything_even_a_refusal() {
    let s = AccountAccess::new(true, true, vec![deny("*")]);
    assert!(s.can(perm::ANTENNE_FORCER, RADIO));
    assert!(s.can(perm::SERVEUR_STOCKAGE, None));
    assert!(s.can_everywhere(perm::STATIONS_SUPPRIMER));
    assert!(s.can_see_station("N-IMPORTE"));
}

#[test]
fn rules_are_validated_a_typo_never_passes_for_a_rule_that_does_nothing() {
    use permission_catalog::{is_valid_pattern, normalize};
    for bad in [
        "",
        "antenne",
        "antenne.voire",
        "antene.*",
        "antenne.voir.*",
        "**",
        "applications.",
        "applications.Wiki",
        "applications.wiki/x",
    ] {
        assert!(!is_valid_pattern(bad), "{bad}");
    }
    for good in [
        "*",
        "antenne.*",
        perm::ANTENNE_VOIR,
        "applications.*",
        "applications.wiki",
        "applications.mon-outil_2",
    ] {
        assert!(is_valid_pattern(good), "{good}");
    }
    assert!(
        normalize(&[allow("antenne.piloteur")])
            .unwrap_err()
            .to_string()
            .contains("antenne.piloteur")
    );
    assert!(
        normalize(&[at("RADIO", allow(perm::COMPTES_VOIR))])
            .unwrap_err()
            .to_string()
            .contains("tout le serveur")
    );
    // Un joker de categorie mixte se pose sur une station : il ne vaut que pour ce qui y a un sens.
    assert_eq!(
        normalize(&[at("radio", allow("stations.*"))]).unwrap(),
        [at("RADIO", allow("stations.*"))]
    );
    // Meme motif, meme portee : le refus gagne, une seule ligne.
    let see = perm::ANTENNE_VOIR;
    assert_eq!(normalize(&[allow(see), deny(see), allow(see)]).unwrap(), [deny(see)]);
}

#[test]
fn the_command_line_form_of_a_rule_reads_back() {
    let rule = at("RADIO", deny("piges.telecharger"));
    assert_eq!(permission_catalog::parse("antenne.*", false), allow("antenne.*"));
    assert_eq!(permission_catalog::parse("piges.telecharger@RADIO", true), rule);
    assert_eq!(permission_catalog::rule_text(&rule), "deny piges.telecharger @RADIO");
}

#[test]
fn every_air_command_has_its_permission_as_the_old_role_gave_it() {
    // `OldRoleRoutes.ProgrammerCommands` : ce que l'ancien serveur réservait au programmateur.
    let programmer_commands = ["ClearPending", "LoadHour", "RemoveHour"];
    for kind in perm::AIR_COMMANDS {
        let needed = perm::for_air_command(kind);
        let has = |role| legacy_roles::station_permissions(role).contains(&needed);
        assert_eq!(has(UserRole::Host), !programmer_commands.contains(kind), "{kind} : {needed}");
        assert!(has(UserRole::Programmer));
        assert!(!has(UserRole::Observer));
    }
    assert_eq!(
        perm::for_air_command("InconnueDuContrat"),
        perm::ANTENNE_PILOTER,
        "le serveur la refuse ensuite comme inconnue, à qui peut piloter"
    );
}

#[test]
fn deducing_gives_back_the_old_role_and_stations_of_a_migrated_account() {
    for role in [UserRole::Observer, UserRole::Host, UserRole::Programmer, UserRole::Admin] {
        for stations in [texts(&[]), texts(&["RADIO"]), texts(&["DEUX", "RADIO"])] {
            let access = legacy_roles::access(role, Some(&stations), true);
            let (deduced_role, mut deduced) = legacy_roles::deduce(&access, &["RADIO", "DEUX", "AUTRE"]);
            deduced.sort();
            assert_eq!((deduced_role, deduced), (role, stations));
        }
    }
}

#[test]
fn deducing_never_says_more_than_the_rules() {
    let of = |role, stations: Option<&[&str]>| legacy_roles::rules(role, stations.map(texts).as_deref());
    // Un refus sur un seul droit : l'animateur n'est plus couvert, reste l'observateur.
    let mut host = of(UserRole::Host, None);
    host.push(deny(perm::PIGES_TELECHARGER));
    assert_eq!(legacy_roles::deduce(&rules(&host), &["RADIO"]).0, UserRole::Observer);
    // Rien de couvert : pour une ancienne image, aucune station.
    let (role, stations) = legacy_roles::deduce(&rules(&[at("RADIO", allow(perm::ANTENNE_PILOTER))]), &["RADIO"]);
    assert_eq!((role, stations), (UserRole::Observer, texts(&[legacy_roles::NO_STATION])));
    // Tout l'administrateur par station partout, sans ce qui etait propre a l'administrateur de tout le serveur : ses stations sont nommees.
    let almost = rules(&of(UserRole::Admin, None));
    assert_eq!(
        legacy_roles::deduce(&almost, &["RADIO", "DEUX"]),
        (UserRole::Admin, texts(&["DEUX", "RADIO"]))
    );
    // Couvert sur une station seulement : seulement elle.
    let mut mixed = of(UserRole::Programmer, Some(&["RADIO"]));
    mixed.extend(of(UserRole::Host, Some(&["DEUX"])));
    assert_eq!(
        legacy_roles::deduce(&rules(&mixed), &["RADIO", "DEUX"]),
        (UserRole::Programmer, texts(&["RADIO"]))
    );
    // Un droit d'application en moins ne change pas l'ancien role.
    let mut no_apps = of(UserRole::Host, None);
    no_apps.retain(|r| !r.pattern.starts_with("applications"));
    assert_eq!(legacy_roles::deduce(&rules(&no_apps), NOBODY).0, UserRole::Host);
}

#[test]
fn a_client_facing_an_old_server_falls_back_on_the_role() {
    let user = |role, stations: &[&str], rules| UserDto {
        id: 1,
        username: "julie".into(),
        display_name: "Julie".into(),
        role,
        is_enabled: true,
        allowed_stations: texts(stations),
        rules,
        ..Default::default()
    };
    let access = user(UserRole::Host, &["RADIO"], None).access();
    assert!(access.can(perm::ANTENNE_PILOTER, RADIO));
    assert!(!access.can(perm::ANTENNE_PILOTER, DEUX));
    assert!(!access.can(perm::ANTENNE_HEURES, RADIO));
    assert!(user(UserRole::Admin, &[], None).access().is_super_admin);
    // Serveur 1.21 : les regles decident, pas le role.
    assert!(
        !user(UserRole::Admin, &[], Some(Vec::new()))
            .access()
            .can_anywhere(perm::ANTENNE_VOIR)
    );
}

#[test]
fn the_summary_says_what_the_account_can_really_do_in_french() {
    let names = ["RADIO", "DEUX"];
    let a = rules(&[
        allow("antenne.*"),
        at("DEUX", deny(perm::ANTENNE_FORCER)),
        at("RADIO", allow(perm::PIGES_ECOUTER)),
        allow(perm::SERVEUR_JOURNAL),
        deny(perm::ANTENNE_HEURES),
    ]);
    let lines = access_summary::lines(&a, &names, None);
    let line = |category: &str, place: &str| lines.iter().find(|l| l.category == category && l.r#where == place).unwrap();
    let says = |l: &AccessSummaryLine, label: &str| l.labels.iter().any(|x| x == label);
    let everywhere = line("Antenne", "toutes les stations");
    assert!(says(everywhere, "Voir l'antenne") && !says(everywhere, "Forcer la prise d'antenne"));
    assert!(says(line("Antenne", "toutes les stations sauf DEUX"), "Forcer la prise d'antenne"));
    assert!(!lines.iter().any(|l| says(l, "Charger ou retirer une heure")), "refusé partout");
    assert_eq!(line("Piges", "RADIO").labels, ["Écouter une pige"]);
    line("Serveur", "tout le serveur");
    assert_eq!(access_summary::sentence(&a, &lines), None);
    let sentence = |a: &AccountAccess| access_summary::sentence(a, &access_summary::lines(a, NOBODY, None)).unwrap();
    assert!(sentence(&AccountAccess::SUPER).contains("Super administrateur"));
    assert!(sentence(&rules(&[])).contains("aucun droit"));
    let text = |rule, names: &[&str]| access_summary::stations_text(&rules(&[rule]), names);
    assert_eq!(text(at("RADIO", allow(perm::ANTENNE_VOIR)), &names), "RADIO");
    assert_eq!(text(allow(perm::ANTENNE_VOIR), &names), "toutes");
    assert_eq!(text(allow(perm::COMPTES_VOIR), &["RADIO"]), "aucune");
}

#[test]
fn declared_applications_become_permissions() {
    let catalog = permission_catalog::with_applications(&[("wiki", "Wiki")]);
    assert_eq!(catalog.len(), permission_catalog::categories().len() + 1);
    let [wiki] = &catalog.last().unwrap().permissions[..] else {
        panic!("une seule application")
    };
    assert_eq!((wiki.code.as_str(), wiki.scope), ("applications.wiki", PermissionScope::Server));
    assert_eq!(
        permission_catalog::with_applications(&[] as &[(&str, &str)]),
        permission_catalog::categories()
    );
    assert!(rules(&[allow("applications.*")]).can(&perm::application("wiki"), None));
    assert!(!rules(&[allow("applications.wiki")]).can(&perm::application("autre"), None));
}
