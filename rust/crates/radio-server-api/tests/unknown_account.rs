//! Seul dans son programme : il compte les verifications de mot de passe de tout le processus.

mod common;

use common::{TestDatabase, account};
use radio_contracts::UserRole;
use radio_server_api::security::UserService;

/// Faute du C# : un compte inconnu ou desactive repondait sans calculer d'empreinte, donc cent fois plus vite : le temps de reponse disait quels comptes existent.
#[tokio::test]
async fn an_unknown_account_costs_as_much_as_a_wrong_password() {
    let base = TestDatabase::new().await;
    let users = UserService::new(&base.db);
    for name in ["admin", "julie"] {
        users
            .upsert(&account(name, Some("motdepasse1"), UserRole::Admin, &[]), None)
            .await
            .unwrap();
    }
    common::sql(&base.db, "UPDATE `Users` SET `IsEnabled` = 0 WHERE `Username` = 'julie'").await;
    for (name, password) in [("inconnu", "motdepasse1"), ("julie", "motdepasse1"), ("admin", "faux")] {
        let before = UserService::verifications();
        assert!(users.check_password(name, password).await.unwrap().is_none());
        assert_eq!(UserService::verifications(), before + 1, "{name}");
    }
}
