//! Comptes de démonstration (sans serveur). Porte de `DemoUserAdminStore.cs`.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::TimeDelta;
use radio_automation::{Clock, SystemClock};
use radio_contracts::{StationSummaryDto, UserDto, UserRole, UserUpsertRequest, text};

use crate::error::{Error, Result};
use crate::files::lock;
use crate::user_admin_store::{UserAdminStore, user_admin_rules};

/// Quatre comptes plausibles en mémoire, un par rôle, avec les mêmes règles que le serveur (identifiant obligatoire, mot de passe de 8 caractères minimum à la création, dernier
/// administrateur actif intouchable, jamais son propre compte). Le compte connecté de la maquette est [`current_user`](Self::current_user) (administrateur).
#[derive(Debug)]
pub struct DemoUserAdminStore {
    users: Mutex<Users>,
}

#[derive(Debug)]
struct Users {
    list: Vec<UserDto>,
    next_id: i32,
}

fn refused<T>(message: &str, status: u16) -> Result<T> {
    Err(Error::UserAdmin {
        message: message.to_owned(),
        status: Some(status),
    })
}

impl Default for DemoUserAdminStore {
    fn default() -> Self {
        Self::new(Arc::new(SystemClock))
    }
}

impl DemoUserAdminStore {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        let now = clock.utc_now();
        let user = |id, username: &str, display_name: &str, role, stations: &[&str], last_login| UserDto {
            id,
            username: username.to_owned(),
            display_name: display_name.to_owned(),
            role,
            is_enabled: true,
            allowed_stations: stations.iter().map(|s| (*s).to_owned()).collect(),
            last_login_utc: last_login,
            ..UserDto::default()
        };
        DemoUserAdminStore {
            users: Mutex::new(Users {
                list: vec![
                    user(
                        1,
                        "admin",
                        "Administrateur",
                        UserRole::Admin,
                        &[],
                        Some(now - TimeDelta::minutes(5)),
                    ),
                    user(
                        2,
                        "marc",
                        "Marc Delorme",
                        UserRole::Programmer,
                        &["RADIO1", "RADIO2"],
                        Some(now - TimeDelta::hours(27)),
                    ),
                    user(
                        3,
                        "julie",
                        "Julie Martin",
                        UserRole::Host,
                        &["RADIO1"],
                        Some(now - TimeDelta::hours(2)),
                    ),
                    user(4, "visiteur", "Visiteur", UserRole::Observer, &[], None),
                ],
                next_id: 5,
            }),
        }
    }

    /// Compte connecté de la démonstration : l'administrateur, pour que la section Comptes soit visible en formation. Il ne se supprime pas.
    pub fn current_user(&self) -> UserDto {
        let users = lock(&self.users);
        users.list.iter().find(|u| u.username == "admin").cloned().unwrap_or_default()
    }

    /// Stations connues de la maquette (cases à cocher du formulaire).
    pub fn stations() -> Vec<StationSummaryDto> {
        let station = |id, code: &str, name: &str, media_count| StationSummaryDto {
            id,
            code: code.to_owned(),
            name: name.to_owned(),
            time_zone: "Europe/Paris".to_owned(),
            is_enabled: true,
            media_count,
            ..StationSummaryDto::default()
        };
        vec![station(1, "RADIO1", "Radio 1", 1204), station(2, "RADIO2", "Radio 2", 618)]
    }
}

#[async_trait]
impl UserAdminStore for DemoUserAdminStore {
    async fn list(&self) -> Result<Vec<UserDto>> {
        Ok(lock(&self.users).list.clone())
    }

    async fn upsert(&self, request: &UserUpsertRequest) -> Result<UserDto> {
        let username = request.username.trim();
        if username.is_empty() || text::len(username) > 64 {
            return refused(
                "Requête refusée par le serveur : Nom d'utilisateur obligatoire (64 caractères max).",
                400,
            );
        }
        let mut users = lock(&self.users);
        let index = users.list.iter().position(|u| text::eq_ignore_case(&u.username, username));
        let existing = index.map(|i| users.list[i].clone());
        let password = request.password.as_deref().unwrap_or_default();
        let too_short = text::len(password) < user_admin_rules::PASSWORD_MIN_LENGTH;
        if existing.is_none() && too_short {
            return refused(
                "Requête refusée par le serveur : Mot de passe de 8 caractères minimum pour un nouveau compte.",
                400,
            );
        }
        if !password.is_empty() && too_short {
            return refused("Requête refusée par le serveur : Mot de passe de 8 caractères minimum.", 400);
        }
        let demoted = request.role != UserRole::Admin || !request.is_enabled;
        if demoted
            && existing
                .as_ref()
                .is_some_and(|e| user_admin_rules::is_last_enabled_admin(&users.list, e))
        {
            return refused(
                "Opération refusée : Impossible de rétrograder ou de désactiver le dernier administrateur actif.",
                409,
            );
        }
        let display_name = Some(request.display_name.trim()).filter(|n| !n.is_empty()).unwrap_or(username);
        let user = UserDto {
            id: existing.as_ref().map_or(users.next_id, |e| e.id),
            username: existing.as_ref().map_or_else(|| username.to_owned(), |e| e.username.clone()),
            display_name: display_name.to_owned(),
            role: request.role,
            is_enabled: request.is_enabled,
            allowed_stations: user_admin_rules::normalize_stations(request.allowed_stations.as_deref().unwrap_or_default()),
            last_login_utc: existing.and_then(|e| e.last_login_utc),
            ..UserDto::default()
        };
        match index {
            Some(i) => users.list[i] = user.clone(),
            None => {
                users.next_id += 1;
                users.list.push(user.clone());
            }
        }
        Ok(user)
    }

    async fn delete(&self, username: &str) -> Result<bool> {
        let mut users = lock(&self.users);
        let Some(index) = users.list.iter().position(|u| text::eq_ignore_case(&u.username, username)) else {
            return Ok(false);
        };
        let user = &users.list[index];
        if user.username == "admin" {
            return refused("Opération refusée : Vous ne pouvez pas supprimer votre propre compte.", 409);
        }
        if user_admin_rules::is_last_enabled_admin(&users.list, user) {
            return refused("Opération refusée : Impossible de supprimer le dernier administrateur actif.", 409);
        }
        users.list.remove(index);
        Ok(true)
    }
}
