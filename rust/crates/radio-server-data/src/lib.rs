//! Base du serveur : schema, migrations, entites et scan de la mediatheque. Portage de src/Server/Radio.Server.Data.
//!
//! Le serveur Rust et le serveur C# ouvrent la meme base, l'un apres l'autre : memes tables, memes encodages (`sql::value`), meme historique de migrations,
//! memes versions de synchronisation. `tests/golden_database.rs` le verifie sur SQLite et MariaDB, avec des fichiers ecrits par le C#.
//!
//! # Lire et ecrire
//!
//! [`RadioDb`] est la base (a cloner sans crainte) ; [`RadioDbContext`] remplace le `DbContext` d'EF : un par operation, a un seul usage a la fois. Il ne
//! prend une connexion que le temps d'une requete ou d'une transaction. Le SQL est ecrit une fois pour les deux bases : noms entre accents graves,
//! valeurs en `?` et [`params!`].
//!
//! ```
//! use radio_server_data::*;
//! use radio_contracts::sync_domains;
//!
//! # async fn exemple(db: &RadioDb, station_id: i32, id: i64, ids: &[i64]) -> Result<bool, DbError> {
//! let mut ctx = db.context();
//!
//! // AsNoTracking().Where(…).OrderBy(…).Take(…).ToListAsync()
//! let recent = ctx.query::<MediaItem>()
//!     .filter("`StationId` = ? AND NOT `IsMissing`", params![station_id])
//!     .filter_if(!ids.is_empty(), "`Id` IN ?", params![list(ids)])
//!     .order_by("`AddedAt` DESC, `Id`").take(50)
//!     .to_list().await?;
//! // Select(…) : quelques colonnes, en uplets.
//! let titles = ctx.query::<MediaItem>().columns::<(i64, String)>("`Id`, `Title`").await?;
//! // Include(c => c.Slots)
//! let clocks = ctx.query::<Clock>().filter("`StationId` = ?", params![station_id]).include().to_list().await?;
//! // Une jointure : `{*}` est la liste des colonnes de l'entite.
//! let used = ctx.load_sql::<Category>(
//!     "SELECT DISTINCT {*} FROM `Categories` JOIN `MediaItems` AS `m` ON `m`.`CategoryId` = `Categories`.`Id` WHERE `m`.`StationId` = ?",
//!     &params![station_id]).await?;
//!
//! // Une ligne suivie n'ecrit que ses colonnes changees ; son jeton de concurrence donne DbError::Concurrency (DbUpdateConcurrencyException).
//! let done = transaction!(ctx, {
//!     let Some(mut hour) = ctx.query::<LogHourRow>().filter("`Id` = ?", params![id]).tracked_first().await? else { return Ok(false) };
//!     hour.is_free = true;
//!     hour.version += 1;
//!     let mut entry = AuditRow { action: "log.free".into(), ..Default::default() };
//!     let mut save = ctx.save();
//!     save.update(&mut hour).add(&mut entry);
//!     save.commit().await?;
//!     // ExecuteUpdate / ExecuteDelete : rendent le nombre de lignes, et ne signalent rien aux postes d'eux-memes.
//!     ctx.query::<GridAssignment>().filter("`ClockId` = ?", params![id]).delete().await?;
//!     sync_versions::mark_changed(&mut ctx, station_id, &[sync_domains::GRID]).await;
//!     Ok::<_, DbError>(true)
//! })?;
//! # let _ = (recent, titles, clocks, used);
//! # Ok(done)
//! # }
//! ```
//!
//! Ce qui remplace quoi :
//!
//! | EF Core | ici |
//! |---|---|
//! | `SaveChanges` avec plusieurs lignes | [`RadioDbContext::save`], tout ou rien, dans l'ordre donne |
//! | `CreateExecutionStrategy` + `BeginTransaction` + `ChangeTracker.Clear` | [`transaction!`] : une ligne suivie vit dans le bloc, il n'y a rien a oublier |
//! | `DbUpdateException` / `DbUpdateConcurrencyException` | [`DbError::Update`] / [`DbError::Concurrency`], et [`is_refused_write`] |
//! | `OriginalValues` | [`Tracked::original`] |
//! | `SqlQueryRaw` | [`RadioDbContext::rows`], [`RadioDbContext::scalar`], [`RadioDbContext::load_sql`] |
//! | intercepteur des versions | automatique dans `save`, `add`, `update`, `remove` ; [`sync_versions::mark_changed`] sinon ; [`SyncBatch`] pour grouper |
//! | `RadioDbReadOnly` | [`RadioDb::read_only`], [`RadioDb::guarded`] |
//!
//! Pas de suivi global : deux lectures de la meme ligne donnent deux valeurs. Les proprietes de navigation qui ne sont pas des lignes filles (listes d'une
//! station, dossiers et categories d'un element, heure d'une ligne du log) n'existent pas : une requete les remplace.
//!
//! # Pourquoi sqlx sans son reservoir de connexions
//!
//! Les pilotes et le protocole sont ceux de sqlx, requetes preparees a l'execution. Le reservoir est propre a ce module (voir `sql::connection`) : celui de
//! sqlx retente une connexion refusee jusqu'au bout du delai au lieu de rendre l'erreur, et ne permet pas de suivre les regles de MySqlConnector que la chaine
//! de connexion du serveur C# regle deja.

#[macro_use]
mod sql;
mod aircheck_archive_entities;
mod alert_entities;
pub mod db_errors;
mod encoder_entities;
mod entities;
mod event_entities;
pub mod iam_accounts;
pub mod media_search;
mod playout_entities;
mod radio_db_context;
mod read_only_db_guard;
mod retry;
pub mod scanning;
mod scheduling_entities;
mod security_entities;
mod server_settings_store;
mod sqlite_connection_setup;
pub mod sync_versions;
mod voice_overlay_columns;
pub mod voice_slot_columns;

pub use aircheck_archive_entities::*;
pub use alert_entities::*;
pub use db_errors::{DbError, is_refused_write};
pub use encoder_entities::*;
pub use entities::*;
pub use event_entities::*;
pub use playout_entities::*;
pub use radio_db_context::*;
pub use read_only_db_guard::ReadOnlyCommandGuard;
pub use scheduling_entities::*;
pub use security_entities::*;
pub use server_settings_store::ServerSettingsStore;
pub use sql::entity::{Entity, Tracked};
pub use sql::query::Query;
pub use sql::save::SaveChanges;
pub use sql::value::{DbRow, FromDb, FromRow, Value, list};
pub use sync_versions::{SyncBatch, SyncSignal, SyncVersionRow};
pub use voice_overlay_columns::VoiceOverlayColumns;

/// Etat des migrations MariaDB.
pub mod migrations {
    pub use crate::sql::migrations::{applied_migrations, known_migrations, pending_migrations};
}
