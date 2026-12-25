//! Comptes via les points d'entrée d'administration de l'API. Porte de `ApiUserAdminStore.cs`.

use std::sync::Arc;

use async_trait::async_trait;
use radio_contracts::{UserDto, UserUpsertRequest};

use super::api_client::ApiClient;
use crate::error::{ApiError, Error, Result};
use crate::files::escape_data;
use crate::user_admin_store::UserAdminStore;

/// GET / PUT /api/users, DELETE /api/users/{nom} (rôle Admin, audités côté serveur). Chaque erreur HTTP devient une [`Error::UserAdmin`] en français : 403 = rôle administrateur requis,
/// 409 = règle métier du serveur (dernier administrateur, propre compte), 400 = requête refusée, 401 = session expirée.
#[derive(Debug, Clone)]
pub struct ApiUserAdminStore(Arc<ApiClient>);

impl ApiUserAdminStore {
    pub fn new(api: Arc<ApiClient>) -> Self {
        ApiUserAdminStore(api)
    }
}

fn guard<T>(answer: Result<T>) -> Result<T> {
    let failed = |message, status| Error::UserAdmin { message, status };
    answer.map_err(|e| match e {
        Error::Api(e) => failed(describe(&e), Some(e.status)),
        Error::Http(m) | Error::CertificateRejected(m) => failed(format!("Serveur injoignable : {m}"), None),
        Error::Timeout(_) => failed("Le serveur ne répond pas (délai dépassé).".to_owned(), None),
        e => e,
    })
}

/// Phrase française pour une erreur de l'API d'administration.
pub fn describe(e: &ApiError) -> String {
    let detail = server_detail(e);
    match e.status {
        403 => "Accès refusé : votre compte n'a pas le droit de gérer les comptes.".to_owned(),
        401 => "Session expirée : reconnectez-vous pour gérer les comptes.".to_owned(),
        409 => format!("Opération refusée : {detail}"),
        400 => format!("Requête refusée par le serveur : {detail}"),
        404 => "Compte introuvable sur le serveur : actualisez la liste (F5).".to_owned(),
        426 => "Mettez à jour le client : le contrat de l'API a changé.".to_owned(),
        _ => format!("Erreur du serveur : {e}"),
    }
}

/// Le détail de l'erreur du contrat, sinon son titre, sinon le message entier.
pub(super) fn server_detail(e: &ApiError) -> String {
    match &e.error {
        Some(error) => error.detail.clone().unwrap_or_else(|| error.error.clone()),
        None => e.to_string(),
    }
}

#[async_trait]
impl UserAdminStore for ApiUserAdminStore {
    async fn list(&self) -> Result<Vec<UserDto>> {
        guard(self.0.get("/api/users").await)
    }

    async fn upsert(&self, request: &UserUpsertRequest) -> Result<UserDto> {
        guard(self.0.put("/api/users", request).await)
    }

    async fn delete(&self, username: &str) -> Result<bool> {
        guard(self.0.delete(&format!("/api/users/{}", escape_data(username))).await)
    }
}
