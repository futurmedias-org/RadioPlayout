//! Comptes : portage de `Security/EscalationGuardTests.cs` et `Api/UserServiceRulesTests.cs`, avec les fautes du C# corrigees ici.

mod common;

use common::{TestDatabase, account, add_station, audit, user};
use radio_contracts::{PermissionRuleDto, UserDto, UserRole, UserUpsertRequest, perm};
use radio_server_api::security::{AuditService, UserChange, UserService};
use radio_server_api::{ApiError, Result};
use radio_server_core::CoreError;
use radio_server_data::{RadioDb, UserRow, params};

fn allow(pattern: &str, station: Option<&str>) -> PermissionRuleDto {
    PermissionRuleDto {
        pattern: pattern.into(),
        station: station.map(Into::into),
        deny: false,
    }
}

fn deny(pattern: &str, station: Option<&str>) -> PermissionRuleDto {
    PermissionRuleDto {
        deny: true,
        ..allow(pattern, station)
    }
}

fn rights(name: &str, rules: &[PermissionRuleDto], super_admin: bool) -> UserUpsertRequest {
    UserUpsertRequest {
        is_super_admin: Some(super_admin),
        rules: Some(rules.to_vec()),
        ..account(name, None, UserRole::Observer, &[])
    }
}

/// Ce que detient « chef » : tous les comptes, et trois droits sur RADIO.
fn chef() -> Vec<PermissionRuleDto> {
    [
        perm::COMPTES_VOIR,
        perm::COMPTES_CREER,
        perm::COMPTES_MODIFIER,
        perm::COMPTES_DROITS,
        perm::COMPTES_SECURITE,
        perm::COMPTES_SUPPRIMER,
    ]
    .map(|p| allow(p, None))
    .into_iter()
    .chain([perm::ANTENNE_VOIR, perm::ANTENNE_PILOTER, perm::PIGES_ECOUTER].map(|p| allow(p, Some("RADIO"))))
    .collect()
}

async fn three_accounts() -> (TestDatabase, UserService) {
    let base = TestDatabase::new().await;
    add_station(&base.db, "RADIO", "Radio").await;
    add_station(&base.db, "DEUX", "Deux").await;
    let users = UserService::new(&base.db);
    let root = account("racine", Some("motdepasse-0"), UserRole::Admin, &[]);
    users.upsert(&root, None).await.unwrap();
    for (name, password, rules) in [("chef", "motdepasse-1", chef()), ("julie", "motdepasse-2", vec![])] {
        let request = UserUpsertRequest {
            password: Some(password.into()),
            ..rights(name, &rules, false)
        };
        users.upsert(&request, None).await.unwrap();
    }
    (base, users)
}

async fn account_of(users: &UserService, name: &str) -> UserDto {
    users.list().await.unwrap().into_iter().find(|u| u.username == name).unwrap()
}

fn escalation(result: Result<UserChange>) -> String {
    match result {
        Err(ApiError::Escalation(text)) => text,
        Err(other) => panic!("autre refus : {other}"),
        Ok(change) => panic!("accepte : {}", change.summary),
    }
}

fn missing(result: Result<UserChange>) -> &'static str {
    match result {
        Err(ApiError::Permission(permission)) => permission,
        Err(other) => panic!("autre refus : {other}"),
        Ok(change) => panic!("accepte : {}", change.summary),
    }
}

/// Texte d'un refus 409.
fn conflict<T>(result: Result<T>) -> String {
    match result {
        Err(ApiError::Core(CoreError::InvalidOperation(text))) => text,
        Err(other) => panic!("autre refus : {other}"),
        Ok(_) => panic!("accepte"),
    }
}

#[tokio::test]
async fn what_the_actor_holds_can_be_given_and_nothing_else() {
    let (_base, users) = three_accounts().await;
    let as_chef = async |rules: &[PermissionRuleDto]| users.change(&rights("julie", rules, false), Some("chef")).await;
    let held = [allow(perm::ANTENNE_VOIR, Some("RADIO")), allow(perm::PIGES_ECOUTER, Some("RADIO"))];
    as_chef(&held).await.unwrap();
    let refused = escalation(as_chef(&[allow(perm::ANTENNE_FORCER, Some("RADIO"))]).await);
    assert!(refused.contains("Forcer la prise d'antenne"), "{refused}");
    for rule in [
        allow(perm::ANTENNE_VOIR, Some("DEUX")),
        // Toutes les stations demandent de le detenir partout.
        allow(perm::ANTENNE_VOIR, None),
        allow(perm::SERVEUR_JOURNAL, None),
    ] {
        escalation(as_chef(&[rule]).await);
    }
}

#[tokio::test]
async fn a_joker_is_worth_everything_it_covers() {
    let (_base, users) = three_accounts().await;
    let as_chef = async |rule| users.change(&rights("julie", &[rule], false), Some("chef")).await;
    escalation(as_chef(allow("antenne.*", Some("RADIO"))).await);
    escalation(as_chef(allow("*", Some("RADIO"))).await);
    escalation(as_chef(allow("*", None)).await);
    as_chef(allow("comptes.*", None)).await.unwrap();
    escalation(as_chef(allow("applications.*", None)).await);
    escalation(as_chef(allow("applications.wiki", None)).await);
}

#[tokio::test]
async fn removing_a_refusal_grants_as_much_as_adding_an_authorisation() {
    let (_base, users) = three_accounts().await;
    let as_chef = async |rules: &[PermissionRuleDto]| users.change(&rights("julie", rules, false), Some("chef")).await;
    let refusal = deny(perm::ANTENNE_FORCER, None);
    let wide = rights("julie", &[allow("antenne.*", None), refusal.clone()], false);
    users.change(&wide, None).await.unwrap();
    escalation(as_chef(&[allow("antenne.*", None)]).await);
    // Ajouter un refus, retirer ce qu'on ne detient pas : permis, ce n'est pas accorder.
    as_chef(&[allow("antenne.*", None), refusal.clone(), deny(perm::ANTENNE_PILOTER, None)])
        .await
        .unwrap();
    as_chef(&[refusal]).await.unwrap();
}

#[tokio::test]
async fn what_the_account_already_had_does_not_count_against_the_actor() {
    let (_base, users) = three_accounts().await;
    let before = [allow(perm::SERVEUR_ALERTES, None), allow(perm::ANTENNE_VOIR, Some("RADIO"))];
    users.change(&rights("julie", &before, false), None).await.unwrap();
    let after = [allow(perm::SERVEUR_ALERTES, None), allow(perm::PIGES_ECOUTER, Some("RADIO"))];
    users.change(&rights("julie", &after, false), Some("chef")).await.unwrap();
    let access = users.access_of_name("julie").await.unwrap();
    assert!(access.can(perm::SERVEUR_ALERTES, None) && access.can(perm::PIGES_ECOUTER, Some("RADIO")));
    assert!(!access.can(perm::ANTENNE_VOIR, Some("RADIO")));
    // Mais prendre ce compte plus large par son mot de passe reviendrait a s'accorder ce droit.
    let reset = UserUpsertRequest {
        password: Some("motdepasse-9".into()),
        ..rights("julie", &after, false)
    };
    let refused = escalation(users.change(&reset, Some("chef")).await);
    assert!(refused.contains("mot de passe"), "{refused}");
}

#[tokio::test]
async fn the_flag_and_a_super_administrator_are_out_of_reach_of_anyone_else() {
    let (_base, users) = three_accounts().await;
    let root = UserUpsertRequest {
        display_name: "Racine".into(),
        role: UserRole::Admin,
        ..rights("racine", &[], true)
    };
    let attempts = [
        rights("julie", &[], true),
        rights("racine", &[], false),
        UserUpsertRequest {
            is_enabled: false,
            ..root.clone()
        },
        UserUpsertRequest {
            display_name: "Autre nom".into(),
            ..root.clone()
        },
        UserUpsertRequest {
            password: Some("motdepasse-pirate".into()),
            ..root
        },
    ];
    for attempt in attempts {
        escalation(users.change(&attempt, Some("chef")).await);
    }
    assert!(matches!(users.delete("racine", Some("chef")).await, Err(ApiError::Escalation(_))));
    assert!(users.check_password("racine", "motdepasse-0").await.unwrap().is_some());

    users.change(&rights("julie", &[], true), Some("racine")).await.unwrap();
    assert_eq!(account_of(&users, "julie").await.is_super_admin, Some(true));
}

#[tokio::test]
async fn nobody_changes_their_own_rights() {
    let (_base, users) = three_accounts().await;
    let more = [chef(), vec![allow("*", None)]].concat();
    let refused = conflict(users.change(&rights("chef", &more, false), Some("chef")).await);
    assert!(refused.contains("vos propres droits"), "{refused}");
    let disabled = UserUpsertRequest {
        is_enabled: false,
        ..rights("chef", &chef(), false)
    };
    conflict(users.change(&disabled, Some("chef")).await);
    // Ni pour en retirer : personne ne s'enferme dehors par megarde.
    conflict(users.change(&rights("chef", &[], false), Some("chef")).await);
}

#[tokio::test]
async fn each_kind_of_change_asks_for_its_own_permission() {
    let (_base, users) = three_accounts().await;
    let with_password = |request: UserUpsertRequest, password: &str| UserUpsertRequest {
        password: Some(password.into()),
        ..request
    };
    let rules = [allow(perm::COMPTES_VOIR, None), allow(perm::COMPTES_MODIFIER, None)];
    let editor = with_password(rights("modif", &rules, false), "motdepasse-3");
    users.change(&editor, None).await.unwrap();
    let renamed = UserUpsertRequest {
        display_name: "Julie M.".into(),
        ..rights("julie", &[], false)
    };
    users.change(&renamed, Some("modif")).await.unwrap();
    assert_eq!(account_of(&users, "julie").await.display_name, "Julie M.");
    let as_editor = async |request: UserUpsertRequest| missing(users.change(&request, Some("modif")).await);
    assert_eq!(as_editor(rights("julie", &rules[..1], false)).await, perm::COMPTES_DROITS);
    assert_eq!(as_editor(with_password(renamed, "motdepasse-4")).await, perm::COMPTES_SECURITE);
    assert_eq!(
        as_editor(with_password(rights("neuf", &[], false), "motdepasse-5")).await,
        perm::COMPTES_CREER
    );
    let deleted = users.delete("julie", Some("modif")).await;
    assert!(matches!(deleted, Err(ApiError::Permission(perm::COMPTES_SUPPRIMER))));
}

#[tokio::test]
async fn an_old_client_cannot_escalate_through_the_role_shortcut() {
    let (_base, users) = three_accounts().await;
    // Poste de moins de 1.21 : il envoie un role. Administrateur sans station : le drapeau.
    escalation(users.change(&account("julie", None, UserRole::Admin, &[]), Some("chef")).await);
    escalation(
        users
            .change(&account("julie", None, UserRole::Host, &["RADIO"]), Some("chef"))
            .await,
    );
    // Renvoyer ce qu'il a lu ne change rien, meme sans droit de changer les droits.
    let read = account_of(&users, "julie").await;
    let stations: Vec<&str> = read.allowed_stations.iter().map(String::as_str).collect();
    users
        .change(&account("julie", None, read.role, &stations), Some("chef"))
        .await
        .unwrap();
    assert_eq!(account_of(&users, "julie").await.rules, Some(vec![]));
}

#[tokio::test]
async fn the_audit_says_before_and_after_and_never_a_secret() {
    let (_base, users) = three_accounts().await;
    let summary = async |request: UserUpsertRequest| users.change(&request, None).await.unwrap().summary;
    let created = UserUpsertRequest {
        password: Some("secret-tres-secret".into()),
        ..rights("marc", &[allow(perm::ANTENNE_VOIR, Some("RADIO"))], false)
    };
    let created = summary(created).await;
    for part in ["création", "allow antenne.voir @RADIO", "mot de passe modifié"] {
        assert!(created.contains(part), "{created}");
    }
    let edited = UserUpsertRequest {
        display_name: "Marc".into(),
        password: Some("autre-secret-tres-long".into()),
        is_enabled: false,
        ..rights("marc", &[deny(perm::PIGES_ECOUTER, Some("RADIO"))], false)
    };
    let edited = summary(edited).await;
    for part in [
        "nom : « marc » → « Marc »",
        "actif → désactivé",
        "règles : 1 → 1",
        "ajoutées : deny piges.ecouter @RADIO",
        "retirées : allow antenne.voir @RADIO",
        "mot de passe modifié",
    ] {
        assert!(edited.contains(part), "{edited}");
    }
    assert!(!created.contains("secret-tres") && !edited.contains("autre-secret"));
    assert!(
        summary(rights("marc", &[], true))
            .await
            .contains("super administrateur : non → oui")
    );
}

/// Deux super administrateurs, deux gestes simultanes qui les retireraient tous : il en reste exactement un. Chacun depuis son propre service, comme deux
/// processus.
async fn exactly_one_survives(db: &RadioDb, rounds: usize) {
    for round in 0..rounds {
        db.context().query::<UserRow>().delete().await.unwrap();
        let [a, b] = ["sa", "sb"].map(|n| format!("{n}{round}"));
        for name in [&a, &b] {
            let request = account(name, Some("motdepasse-a"), UserRole::Admin, &[]);
            UserService::new(db).upsert(&request, None).await.unwrap();
        }
        let demote = async |name: &str| UserService::new(db).change(&rights(name, &[], false), None).await.map(|_| ());
        let disable = async |name: &str| {
            let request = UserUpsertRequest {
                is_enabled: false,
                ..rights(name, &[], true)
            };
            UserService::new(db).change(&request, None).await.map(|_| ())
        };
        let delete = async |name: &str| UserService::new(db).delete(name, None).await.map(|_| ());
        let outcomes = match round % 3 {
            0 => tokio::join!(demote(&a), demote(&b)),
            1 => tokio::join!(disable(&a), delete(&b)),
            _ => tokio::join!(delete(&a), delete(&b)),
        };
        let mut ctx = db.context();
        let left = ctx.query::<UserRow>().filter("`IsSuperAdmin` = 1 AND `IsEnabled` = 1", params![]);
        assert_eq!(left.count().await.unwrap(), 1, "tour {round} : un seul geste passe");
        let refused = match outcomes {
            (Ok(()), Err(e)) | (Err(e), Ok(())) => conflict::<()>(Err(e)),
            other => panic!("tour {round} : {other:?}"),
        };
        assert!(refused.contains("dernier super administrateur"), "{refused}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exactly_one_super_administrator_survives_simultaneous_requests() {
    exactly_one_survives(&TestDatabase::new().await.db, 6).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exactly_one_super_administrator_survives_on_maria_db() {
    let Some(base) = TestDatabase::maria().await else { return };
    exactly_one_survives(&base.db, 6).await;
    base.drop().await;
}

#[tokio::test]
async fn the_rule_only_blocks_the_last_one_a_disabled_one_does_not_count() {
    let base = TestDatabase::new().await;
    let users = UserService::new(&base.db);
    users
        .upsert(&account("a", Some("motdepasse-a"), UserRole::Admin, &[]), None)
        .await
        .unwrap();
    let off = UserUpsertRequest {
        is_enabled: false,
        ..account("b", Some("motdepasse-b"), UserRole::Admin, &[])
    };
    users.upsert(&off, None).await.unwrap();
    conflict(users.change(&rights("a", &[], false), None).await);
    conflict(users.delete("a", None).await);
    assert!(users.delete("b", None).await.unwrap());
    // Une base sans aucun super administrateur n'empeche rien : on peut en designer un.
    common::sql(&base.db, "UPDATE `Users` SET `IsSuperAdmin` = 0").await;
    let request = UserUpsertRequest {
        password: Some("motdepasse-x".into()),
        ..rights("x", &[], false)
    };
    users.change(&request, None).await.unwrap();
    let named = users.change(&rights("x", &[], true), None).await.unwrap();
    assert_eq!(named.user.is_super_admin, Some(true));
}

/// « admin » et « julie », comme `UserServiceRulesTests`.
async fn admin_and_julie() -> (TestDatabase, UserService) {
    let base = TestDatabase::new().await;
    let users = UserService::new(&base.db);
    users
        .upsert(&account("admin", Some("motdepasse1"), UserRole::Admin, &[]), None)
        .await
        .unwrap();
    users
        .upsert(&account("julie", Some("motdepasse2"), UserRole::Host, &["RADIO"]), None)
        .await
        .unwrap();
    (base, users)
}

const LAST: &str = "Impossible de retirer ce drapeau ou de désactiver le dernier super administrateur actif.";
const LAST_DELETED: &str = "Impossible de supprimer le dernier super administrateur actif.";

#[tokio::test]
async fn deleting_your_own_account_is_refused_and_the_last_admin_is_protected_even_without_an_actor() {
    let (_base, users) = admin_and_julie().await;
    let own = "Vous ne pouvez pas supprimer votre propre compte.";
    assert_eq!(conflict(users.delete("admin", Some("admin")).await), own);
    assert_eq!(conflict(users.delete("admin", Some("ADMIN")).await), own);
    assert_eq!(conflict(users.delete("admin", None).await), LAST_DELETED);
    assert!(users.delete("julie", Some("admin")).await.unwrap());
    assert!(!users.delete("inconnu", Some("admin")).await.unwrap());
}

#[tokio::test]
async fn demoting_or_disabling_the_last_enabled_admin_is_refused_for_everyone() {
    let (_base, users) = admin_and_julie().await;
    assert_eq!(
        conflict(users.upsert(&account("admin", None, UserRole::Host, &[]), None).await),
        LAST
    );
    let disabled = UserUpsertRequest {
        is_enabled: false,
        ..account("admin", None, UserRole::Admin, &[])
    };
    assert!(matches!(users.upsert(&disabled, Some("julie")).await, Err(ApiError::Permission(_))));
    // Rester administrateur actif reste possible : nom, mot de passe.
    let kept = UserUpsertRequest {
        display_name: "Admin principal".into(),
        ..account("admin", Some("motdepasse9"), UserRole::Admin, &[])
    };
    assert_eq!(users.upsert(&kept, Some("admin")).await.unwrap().display_name, "Admin principal");
    assert!(users.check_password("admin", "motdepasse9").await.unwrap().is_some());
}

#[tokio::test]
async fn an_admin_cannot_demote_itself_but_another_one_can() {
    let (_base, users) = admin_and_julie().await;
    let role = |name: &str, role| account(name, None, role, &[]);
    let second = account("admin2", Some("motdepasse8"), UserRole::Admin, &[]);
    users.upsert(&second, Some("admin")).await.unwrap();
    let refused = conflict(users.upsert(&role("admin", UserRole::Host), Some("admin")).await);
    assert_eq!(
        refused,
        "Vous ne pouvez pas changer vos propres droits : demandez-le à un autre compte."
    );
    let off = |name: &str| UserUpsertRequest {
        is_enabled: false,
        ..role(name, UserRole::Admin)
    };
    conflict(users.upsert(&off("admin"), Some("admin")).await);
    let demoted = users.upsert(&role("admin", UserRole::Host), Some("admin2")).await.unwrap();
    assert_eq!(demoted.role, UserRole::Host);
    assert_eq!(conflict(users.upsert(&off("admin2"), None).await), LAST);
    assert_eq!(conflict(users.delete("admin2", None).await), LAST_DELETED);
    let back = users.upsert(&role("admin", UserRole::Admin), Some("admin2")).await.unwrap();
    assert_eq!(back.role, UserRole::Admin);
    assert!(users.delete("admin2", Some("admin")).await.unwrap());
}

#[tokio::test]
async fn a_disabled_admin_does_not_count_and_can_be_deleted_or_demoted() {
    let (_base, users) = admin_and_julie().await;
    let former = |role, password| UserUpsertRequest {
        is_enabled: false,
        ..account("ancien", password, role, &[])
    };
    users
        .upsert(&former(UserRole::Admin, Some("motdepasse7")), Some("admin"))
        .await
        .unwrap();
    let demoted = users.upsert(&former(UserRole::Observer, None), Some("admin")).await.unwrap();
    assert_eq!(demoted.role, UserRole::Observer);
    users.upsert(&former(UserRole::Admin, None), Some("admin")).await.unwrap();
    assert!(users.delete("ancien", Some("admin")).await.unwrap());
    let names: Vec<_> = users.list().await.unwrap().into_iter().map(|u| u.username).collect();
    assert_eq!(names, ["admin", "julie"]);
}

/// Faute du C# : sur MariaDB, une ligne d'audit au nom trop long pour sa colonne etait refusee par la base, donc perdue ; un essai de connexion au nom demesure ne
/// laissait aucune trace.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overlong_name_is_still_audited() {
    for base in [Some(TestDatabase::new().await), TestDatabase::maria().await].into_iter().flatten() {
        let name = "é".repeat(500);
        AuditService::new(&base.db)
            .refused(&name, "login", None, None, Some("127.0.0.1"))
            .await;
        let lines = audit(&base.db, "login").await;
        assert_eq!(lines.len(), 1);
        assert!(
            name.starts_with(&lines[0].user) && lines[0].user.chars().count() >= 32,
            "{}",
            lines[0].user
        );
        base.drop().await;
    }
}

/// Faute du C# : MariaDB ignore la casse et les accents d'un nom, la comparaison du serveur seulement la casse. « jose » connecte pouvait donc changer ses propres
/// droits en s'adressant a « josé ».
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accent_does_not_open_ones_own_rights_on_maria_db() {
    let Some(base) = TestDatabase::maria().await else { return };
    let users = UserService::new(&base.db);
    for name in ["jose", "autre"] {
        users
            .upsert(&account(name, Some("motdepasse1"), UserRole::Admin, &[]), None)
            .await
            .unwrap();
    }
    assert_eq!(user(&base.db, "josé").await.username, "jose", "la base les confond");
    let refused = conflict(users.change(&rights("josé", &[], false), Some("jose")).await);
    assert!(refused.contains("vos propres droits"), "{refused}");
    conflict(users.delete("josé", Some("jose")).await);
    base.drop().await;
}

/// Les mots de passe tires au sort n'ont que des caracteres sans ambiguite, tous possibles.
#[test]
fn a_generated_password_is_readable_and_unpredictable() {
    let all: String = (0..200).map(|_| UserService::generate_password(14)).collect();
    assert_eq!(all.len(), 200 * 14);
    assert!(all.chars().all(|c| c.is_ascii_alphanumeric() && !"0O1lIio".contains(c)));
    let mut kinds: Vec<char> = all.chars().collect();
    kinds.sort_unstable();
    kinds.dedup();
    assert_eq!(kinds.len(), 55);
}
