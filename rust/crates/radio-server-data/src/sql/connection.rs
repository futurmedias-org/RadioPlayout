//! Connexions et leur reserve.
//!
//! La reserve de sqlx n'est pas employee : elle retente une connexion refusee jusqu'a son delai d'attente, ce qui cache a l'appelant une base
//! arretee, alors que le C# echoue tout de suite puis suit sa strategie de reprise ; elle ne sait pas non plus reconnaitre une connexion abandonnee
//! au milieu d'une transaction ouverte par nos soins. Celle-ci garde les regles de MySqlConnector : 100 connexions au plus, une connexion inactive
//! verifiee avant d'etre rendue, une connexion en cours d'usage quand sa tache est annulee fermee et jamais reemployee.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sqlx::mysql::{MySqlArguments, MySqlConnection};
use sqlx::sqlite::{SqliteArguments, SqliteConnection};
use sqlx::{AssertSqlSafe, Connection as _, Executor};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::connection_string::{BackendSettings, ConnectSettings};
use super::value::{DbRow, Value};
use crate::db_errors::DbError;
use crate::read_only_db_guard::ReadOnlyCommandGuard;

/// Au-dela, une connexion inactive est verifiee avant d'etre reemployee.
const PING_AFTER: Duration = Duration::from_millis(500);
/// Au-dela, une connexion inactive est fermee (`ConnectionIdleTimeout` de MySqlConnector).
const IDLE_TIMEOUT: Duration = Duration::from_secs(180);
/// Au-dela de ce nombre de valeurs, une liste d'entiers part en toutes lettres : MariaDB n'accepte que 65 535 parametres.
const MAX_LIST_PARAMETERS: usize = 1000;

enum Connection {
    MySql(Box<MySqlConnection>),
    Sqlite(Box<SqliteConnection>),
}

/// Une connexion ouverte.
pub struct Session {
    connection: Connection,
    guard: Option<Arc<ReadOnlyCommandGuard>>,
    command_timeout: Duration,
    /// Commande lancee et pas finie, ou transaction ouverte : la connexion ne retourne pas a la reserve en cet etat.
    busy: bool,
    pub(crate) in_transaction: bool,
}

impl Session {
    pub(crate) async fn open(
        settings: &ConnectSettings,
        guard: Option<Arc<ReadOnlyCommandGuard>>,
        with_database: bool,
    ) -> Result<Self, DbError> {
        let connect = async {
            Ok(match &settings.backend {
                BackendSettings::MySql { options, database } => {
                    let named = with_database && !database.is_empty();
                    let options = if named {
                        options.as_ref().clone().database(database)
                    } else {
                        options.as_ref().clone()
                    };
                    let mut connection = MySqlConnection::connect_with(&options).await?;
                    // Le serveur arrete de lui-meme une requete que le client a cesse d'attendre. Une variable de MariaDB seulement.
                    let limit = format!("SET SESSION max_statement_time = {}", settings.command_timeout.as_secs());
                    if let Err(error) = connection.execute(sqlx::raw_sql(AssertSqlSafe(limit))).await
                        && !matches!(error, sqlx::Error::Database(_))
                    {
                        return Err(error);
                    }
                    Connection::MySql(Box::new(connection))
                }
                BackendSettings::Sqlite { options } => Connection::Sqlite(Box::new(SqliteConnection::connect_with(options).await?)),
            })
        };
        let connection = tokio::time::timeout(settings.connect_timeout, connect)
            .await
            .unwrap_or_else(|_| {
                Err(sqlx::Error::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "connexion a la base : delai depasse",
                )))
            })
            .map_err(DbError::Connection)?;
        Ok(Self {
            connection,
            guard,
            command_timeout: settings.command_timeout,
            busy: false,
            in_transaction: false,
        })
    }

    pub(crate) fn is_mysql(&self) -> bool {
        matches!(self.connection, Connection::MySql(_))
    }

    /// Lit toutes les lignes d'une requete.
    pub(crate) async fn fetch(&mut self, sql: &str, params: &[Value]) -> Result<Vec<DbRow>, DbError> {
        self.run(sql, params, |connection, sql, args| {
            Box::pin(async move {
                Ok(match (connection, args) {
                    (Connection::MySql(c), Args::MySql(args, persistent)) => {
                        let query = sqlx::query_with(AssertSqlSafe(sql), args).persistent(persistent);
                        query.fetch_all(c.as_mut()).await?.into_iter().map(DbRow::MySql).collect()
                    }
                    (Connection::Sqlite(c), Args::Sqlite(args, persistent)) => {
                        let query = sqlx::query_with(AssertSqlSafe(sql), args).persistent(persistent);
                        query.fetch_all(c.as_mut()).await?.into_iter().map(DbRow::Sqlite).collect()
                    }
                    _ => unreachable!("parametres de l'autre base"),
                })
            })
        })
        .await
    }

    /// Execute une commande et rend le nombre de lignes touchees (trouvees, pour un UPDATE).
    pub(crate) async fn execute(&mut self, sql: &str, params: &[Value]) -> Result<u64, DbError> {
        self.run(sql, params, |connection, sql, args| {
            Box::pin(async move {
                Ok(match (connection, args) {
                    (Connection::MySql(c), Args::MySql(args, persistent)) => sqlx::query_with(AssertSqlSafe(sql), args)
                        .persistent(persistent)
                        .execute(c.as_mut())
                        .await?
                        .rows_affected(),
                    (Connection::Sqlite(c), Args::Sqlite(args, persistent)) => sqlx::query_with(AssertSqlSafe(sql), args)
                        .persistent(persistent)
                        .execute(c.as_mut())
                        .await?
                        .rows_affected(),
                    _ => unreachable!("parametres de l'autre base"),
                })
            })
        })
        .await
    }

    /// Execute un texte sans parametre (schema, transactions), hors du protocole prepare.
    pub(crate) async fn raw(&mut self, sql: &str) -> Result<(), DbError> {
        self.busy = true;
        let query = sqlx::raw_sql(AssertSqlSafe(sql.to_owned()));
        let command = async {
            match &mut self.connection {
                Connection::MySql(c) => c.execute(query).await.map(|_| ()),
                Connection::Sqlite(c) => c.execute(query).await.map(|_| ()),
            }
        };
        let result = tokio::time::timeout(self.command_timeout, command).await;
        self.finished(result)
    }

    async fn run<T>(
        &mut self,
        sql: &str,
        params: &[Value],
        command: impl for<'a> FnOnce(&'a mut Connection, String, Args) -> super::BoxFuture<'a, Result<T, sqlx::Error>>,
    ) -> Result<T, DbError> {
        if let Some(guard) = &self.guard {
            guard.check(sql)?;
        }
        let (sql, args) = self.prepare(sql, params)?;
        self.busy = true;
        let result = tokio::time::timeout(self.command_timeout, command(&mut self.connection, sql, args)).await;
        self.finished(result)
    }

    /// La connexion reste bonne apres une reponse de la base, meme un refus ; apres une coupure ou un delai depasse, elle ne sert plus.
    fn finished<T>(&mut self, result: Result<Result<T, sqlx::Error>, tokio::time::error::Elapsed>) -> Result<T, DbError> {
        match result {
            Ok(Ok(value)) => {
                self.busy = false;
                Ok(value)
            }
            Ok(Err(error)) => {
                self.busy = matches!(
                    error,
                    sqlx::Error::Io(_) | sqlx::Error::Tls(_) | sqlx::Error::Protocol(_) | sqlx::Error::WorkerCrashed
                );
                Err(DbError::Query(error))
            }
            Err(_) => Err(DbError::Timeout(self.command_timeout.as_secs())),
        }
    }

    fn prepare(&self, sql: &str, params: &[Value]) -> Result<(String, Args), DbError> {
        let encode = |e: sqlx::error::BoxDynError| DbError::Query(sqlx::Error::Encode(e));
        let has_list = params.iter().any(|p| matches!(p, Value::List(_)));
        // Une requete dont le texte depend de la longueur d'une liste ne se garde pas en cache.
        let expanded = if has_list {
            Some(expand_lists(sql, params, self.is_mysql())?)
        } else {
            None
        };
        let (sql, params) = expanded.as_ref().map_or((sql, params), |(s, p)| (s.as_str(), p.as_slice()));
        let args = if self.is_mysql() {
            let mut args = MySqlArguments::default();
            params.iter().try_for_each(|p| p.bind_mysql(&mut args)).map_err(encode)?;
            Args::MySql(args, !has_list)
        } else {
            let mut args = SqliteArguments::default();
            params.iter().try_for_each(|p| p.bind_sqlite(&mut args)).map_err(encode)?;
            Args::Sqlite(args, !has_list)
        };
        Ok((sql.to_owned(), args))
    }

    pub(crate) async fn begin(&mut self) -> Result<(), DbError> {
        // SQLite : le verrou d'ecriture est pris des l'ouverture, comme Microsoft.Data.Sqlite ; une lecture suivie d'une ecriture ne bute pas dessus.
        self.raw(if self.is_mysql() { "START TRANSACTION" } else { "BEGIN IMMEDIATE" })
            .await?;
        self.in_transaction = true;
        Ok(())
    }

    pub(crate) async fn commit(&mut self) -> Result<(), DbError> {
        self.raw("COMMIT").await?;
        self.in_transaction = false;
        Ok(())
    }

    /// Une annulation impossible condamne la connexion : la base annule d'elle-meme a sa fermeture.
    pub(crate) async fn rollback(&mut self) {
        if !self.busy && self.raw("ROLLBACK").await.is_ok() {
            self.in_transaction = false;
        }
    }

    async fn is_alive(&mut self) -> bool {
        match &mut self.connection {
            Connection::MySql(c) => matches!(tokio::time::timeout(Duration::from_secs(5), c.ping()).await, Ok(Ok(()))),
            Connection::Sqlite(_) => true,
        }
    }

    async fn close(self) {
        let _ = match self.connection {
            Connection::MySql(c) => c.close().await,
            Connection::Sqlite(c) => c.close().await,
        };
    }
}

enum Args {
    MySql(MySqlArguments, bool),
    Sqlite(SqliteArguments, bool),
}

/// Remplace chaque `?` qui porte une liste : autant de parametres que de valeurs, ou les entiers en toutes lettres quand la liste est longue.
fn expand_lists(sql: &str, params: &[Value], mysql: bool) -> Result<(String, Vec<Value>), DbError> {
    let mut out = String::with_capacity(sql.len() + 64);
    let mut values = Vec::with_capacity(params.len());
    let mut remaining = params.iter();
    let mut quote = None;
    for c in sql.chars() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None if matches!(c, '\'' | '"' | '`') => quote = Some(c),
            None if c == '?' => {
                match remaining.next() {
                    Some(Value::List(list)) if list.is_empty() => out.push_str("(SELECT 1 FROM (SELECT 1 AS x) AS vide WHERE 1 = 0)"),
                    Some(Value::List(list)) => {
                        let long = list.len() > MAX_LIST_PARAMETERS;
                        out.push('(');
                        for (i, value) in list.iter().enumerate() {
                            if i > 0 {
                                out.push_str(", ");
                            }
                            match value {
                                Value::Int(n) if long => out.push_str(&n.to_string()),
                                value => {
                                    out.push('?');
                                    values.push(value.clone());
                                }
                            }
                        }
                        out.push(')');
                    }
                    Some(value) => {
                        out.push('?');
                        values.push(value.clone());
                    }
                    None => return Err(DbError::InvalidOperation("Moins de valeurs que de « ? » dans la requete".into())),
                }
                continue;
            }
            None => {}
        }
        out.push(c);
    }
    let limit = if mysql { 65_535 } else { 32_766 };
    if values.len() > limit {
        return Err(DbError::InvalidOperation(format!(
            "Trop de parametres dans la requete ({})",
            values.len()
        )));
    }
    Ok((out, values))
}

/// Reserve de connexions d'une base.
pub(crate) struct Pool {
    pub settings: ConnectSettings,
    pub guard: Option<Arc<ReadOnlyCommandGuard>>,
    idle: Mutex<Vec<(Session, Instant)>>,
    permits: Arc<Semaphore>,
}

impl Pool {
    pub(crate) fn new(settings: ConnectSettings, guard: Option<Arc<ReadOnlyCommandGuard>>) -> Self {
        let permits = Arc::new(Semaphore::new(settings.max_pool_size));
        Self {
            settings,
            guard,
            idle: Mutex::default(),
            permits,
        }
    }

    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<(Session, Instant)>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) async fn acquire(self: &Arc<Self>) -> Result<Pooled, DbError> {
        let permit = tokio::time::timeout(self.settings.connect_timeout, Arc::clone(&self.permits).acquire_owned());
        let permit = match permit.await {
            Ok(Ok(permit)) => permit,
            _ => return Err(DbError::InvalidOperation("Toutes les connexions a la base sont occupees".into())),
        };
        let expired: Vec<_> = self.idle().extract_if(.., |(_, since)| since.elapsed() > IDLE_TIMEOUT).collect();
        for (session, _) in expired {
            session.close().await;
        }
        loop {
            let Some((mut session, since)) = self.idle().pop() else { break };
            if since.elapsed() < PING_AFTER || session.is_alive().await {
                return Ok(Pooled {
                    session: Some(session),
                    pool: Arc::clone(self),
                    _permit: permit,
                });
            }
        }
        let session = Session::open(&self.settings, self.guard.clone(), true).await?;
        Ok(Pooled {
            session: Some(session),
            pool: Arc::clone(self),
            _permit: permit,
        })
    }

    /// Ferme les connexions inactives (`ClearPool`).
    pub(crate) async fn close(&self) {
        let sessions = std::mem::take(&mut *self.idle());
        for (session, _) in sessions {
            session.close().await;
        }
    }
}

/// Une connexion empruntee a la reserve, rendue a sa liberation si elle est en etat de resservir.
pub(crate) struct Pooled {
    session: Option<Session>,
    pool: Arc<Pool>,
    _permit: OwnedSemaphorePermit,
}

impl std::ops::Deref for Pooled {
    type Target = Session;
    fn deref(&self) -> &Session {
        self.session.as_ref().expect("connexion deja rendue")
    }
}

impl std::ops::DerefMut for Pooled {
    fn deref_mut(&mut self) -> &mut Session {
        self.session.as_mut().expect("connexion deja rendue")
    }
}

impl Drop for Pooled {
    fn drop(&mut self) {
        if let Some(session) = self.session.take()
            && !session.busy
            && !session.in_transaction
        {
            self.pool.idle().push((session, Instant::now()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{list, params};

    #[test]
    fn a_list_becomes_as_many_parameters_as_values() {
        let (sql, values) = expand_lists(
            "a = ? AND b IN ? AND c = '?' AND `d?` NOT IN ?",
            &params![1, list([2, 3]), list::<i32>([])],
            true,
        )
        .unwrap();
        assert_eq!(
            sql,
            "a = ? AND b IN (?, ?) AND c = '?' AND `d?` NOT IN (SELECT 1 FROM (SELECT 1 AS x) AS vide WHERE 1 = 0)"
        );
        assert_eq!(values, params![1, 2, 3]);
    }

    #[test]
    fn a_long_list_of_integers_is_written_in_full() {
        let (sql, values) = expand_lists("a IN ? AND b = ?", &params![list(0..70_000), 5], true).unwrap();
        assert!(sql.ends_with("69999) AND b = ?"));
        assert_eq!(values, params![5]);
        assert!(expand_lists("a IN ?", &params![list((0..70_000).map(|n| n.to_string()))], true).is_err());
    }
}
