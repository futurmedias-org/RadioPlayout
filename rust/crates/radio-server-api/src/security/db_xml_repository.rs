//! Porte de `Security/DbXmlRepository.cs`.

use radio_contracts::{DateTime, text};
use radio_server_core::CoreError;
use radio_server_data::{DbError, RadioDb, ServerSettingRow, params};

/// Cles de la protection des donnees (cookie de session de l'administration web, jetons antiforgery, messages flash) gardees en base, table ServerSettings
/// (« dataprotection.key:key-… »), comme le secret des jetons des postes : elles survivent au redemarrage et au remplacement du pod, et valent pour toute
/// instance sur la meme base (ADR-0044), serveur C# compris. Non chiffrees au repos : la base est deja le coffre du serveur.
#[derive(Clone)]
pub struct DbXmlRepository {
    db: RadioDb,
}

impl DbXmlRepository {
    pub const PREFIX: &str = "dataprotection.key:";
    const MAX_KEY_LENGTH: usize = 64;
    const MAX_VALUE_LENGTH: usize = 2048;

    pub fn new(db: &RadioDb) -> Self {
        Self { db: db.clone() }
    }

    /// Les elements XML, du plus ancien au plus recent.
    pub async fn all(&self) -> Result<Vec<String>, DbError> {
        self.db
            .context()
            .query::<ServerSettingRow>()
            .filter("`Key` LIKE ?", params![format!("{}%", Self::PREFIX)])
            .order_by("`UpdatedAtUtc`")
            .columns("`Value`")
            .await
    }

    pub async fn store(&self, element: &str, friendly_name: &str) -> Result<(), CoreError> {
        let key = format!("{}{friendly_name}", Self::PREFIX);
        let key = text::truncate(&key, Self::MAX_KEY_LENGTH);
        let length = text::len(element);
        if length > Self::MAX_VALUE_LENGTH {
            return Err(CoreError::InvalidOperation(format!(
                "Clé de protection des données trop longue pour la table ServerSettings ({length} caractères)."
            )));
        }
        let mut ctx = self.db.context();
        let row = ctx
            .query::<ServerSettingRow>()
            .filter("`Key` = ?", params![key])
            .tracked_first()
            .await?;
        match row {
            Some(mut row) => {
                row.value = element.to_owned();
                row.updated_at_utc = DateTime::utc_now();
                ctx.update(&mut row).await?;
            }
            None => {
                ctx.add(&mut ServerSettingRow {
                    key: key.to_owned(),
                    value: element.to_owned(),
                    updated_at_utc: DateTime::utc_now(),
                })
                .await?;
            }
        }
        Ok(())
    }
}
