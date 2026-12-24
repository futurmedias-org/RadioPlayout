//! Erreurs de la base, MariaDB comme SQLite.

use sqlx::mysql::MySqlDatabaseError;
use sqlx::sqlite::SqliteError;

/// `SQLITE_CONSTRAINT`.
const SQLITE_CONSTRAINT: i32 = 19;

/// Erreurs de MariaDB par lesquelles la base refuse une ecriture pour de bon.
mod mysql {
    pub const COLUMN_CANNOT_BE_NULL: u16 = 1048;
    pub const DUPLICATE_KEY_ENTRY: u16 = 1062;
    pub const DATA_OUT_OF_RANGE: u16 = 1264;
    pub const TRUNCATED_WRONG_VALUE_FOR_FIELD: u16 = 1366;
    pub const DATA_TOO_LONG: u16 = 1406;
    pub const ROW_IS_REFERENCED_2: u16 = 1451;
    pub const NO_REFERENCED_ROW_2: u16 = 1452;
    pub const DUPLICATE_ENTRY_WITH_KEY_NAME: u16 = 1586;
}

/// Interblocage : InnoDB a deja annule toute la transaction.
const DEADLOCK: u16 = 1213;

/// Ce qu'une operation sur la base peut rendre d'autre que son resultat.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// La base ne repond pas (`DbException` a l'ouverture).
    #[error("{}", message(.0))]
    Connection(#[source] sqlx::Error),
    /// Une requete a echoue (`DbException`).
    #[error("{}", message(.0))]
    Query(#[source] sqlx::Error),
    /// Un enregistrement a echoue (`DbUpdateException`).
    #[error("{}", message(.0))]
    Update(#[source] sqlx::Error),
    /// La ligne a ete modifiee ou supprimee depuis sa lecture (`DbUpdateConcurrencyException`).
    #[error("La ligne a ete modifiee ou supprimee depuis sa lecture")]
    Concurrency,
    /// Une ecriture a ete tentee sur une connexion en lecture seule (`ReadOnlyViolationException`).
    #[error("Base en lecture seule : ecriture refusee ({0})")]
    ReadOnly(String),
    /// La requete n'a pas repondu dans le delai (en secondes) ; sa connexion est abandonnee.
    #[error("La base n'a pas repondu en {0} s")]
    Timeout(u64),
    /// Emploi incorrect (`InvalidOperationException`).
    #[error("{0}")]
    InvalidOperation(String),
    /// Chaine de connexion ou fournisseur incorrect (`ArgumentException`).
    #[error("{0}")]
    Config(String),
}

/// Le texte de la base seul, comme en C# ; sqlx y ajoute sinon un prefixe anglais.
fn message(error: &sqlx::Error) -> String {
    match error {
        sqlx::Error::Database(e) => e.message().to_owned(),
        e => e.to_string(),
    }
}

impl DbError {
    fn sqlx(&self) -> Option<&sqlx::Error> {
        match self {
            DbError::Connection(e) | DbError::Query(e) | DbError::Update(e) => Some(e),
            _ => None,
        }
    }

    /// Numero d'erreur de MariaDB, si c'est elle qui a repondu.
    pub fn mysql_code(&self) -> Option<u16> {
        self.sqlx()?
            .as_database_error()?
            .try_downcast_ref::<MySqlDatabaseError>()
            .map(MySqlDatabaseError::number)
    }

    /// Code d'erreur principal de SQLite.
    pub fn sqlite_code(&self) -> Option<i32> {
        use sqlx::error::DatabaseError;
        let code = self.sqlx()?.as_database_error()?.try_downcast_ref::<SqliteError>()?.code()?;
        code.parse::<i32>().ok().map(|c| c & 0xFF)
    }

    /// Panne passagere que la strategie d'execution retente (`MySqlTransientExceptionDetector` de Pomelo) : trop de connexions, attente de verrou
    /// depassee, interblocage, serveur injoignable, delai.
    pub(crate) fn is_transient(&self) -> bool {
        match self {
            DbError::Connection(sqlx::Error::Io(_)) | DbError::Timeout(_) => true,
            _ => matches!(self.mysql_code(), Some(1040 | 1042 | 1205 | DEADLOCK | 1614)),
        }
    }

    pub(crate) fn is_deadlock(&self) -> bool {
        self.mysql_code() == Some(DEADLOCK)
    }

    pub(crate) fn into_update(self) -> Self {
        match self {
            DbError::Query(e) => DbError::Update(e),
            e => e,
        }
    }
}

/// Vrai si la base a repondu et refuse cette ecriture (doublon, cle etrangere, colonne obligatoire, valeur hors bornes, ligne disparue) : la refaire
/// donnera le meme refus. Faux pour tout le reste (coupure, delai, verrou, disque plein, base en lecture seule) : l'ecriture passera au retour de la
/// base, elle ne doit pas etre perdue.
pub fn is_refused_write(error: &DbError) -> bool {
    matches!(error, DbError::Concurrency)
        || error.sqlite_code() == Some(SQLITE_CONSTRAINT)
        || matches!(
            error.mysql_code(),
            Some(
                mysql::DUPLICATE_KEY_ENTRY
                    | mysql::DUPLICATE_ENTRY_WITH_KEY_NAME
                    | mysql::ROW_IS_REFERENCED_2
                    | mysql::NO_REFERENCED_ROW_2
                    | mysql::COLUMN_CANNOT_BE_NULL
                    | mysql::DATA_TOO_LONG
                    | mysql::TRUNCATED_WRONG_VALUE_FOR_FIELD
                    | mysql::DATA_OUT_OF_RANGE
            )
        )
}
