//! Base ouverte ([`RadioDb`]) et contexte de travail ([`RadioDbContext`]).

use std::collections::BTreeSet;
use std::sync::Arc;

use radio_contracts::text;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};

use crate::db_errors::DbError;
use crate::read_only_db_guard::ReadOnlyCommandGuard;
use crate::retry::Retry;
use crate::sql::connection::{Pool, Pooled};
use crate::sql::entity::{Entity, Tracked};
use crate::sql::query::{self, Query};
use crate::sql::save::{Ops, SaveChanges};
use crate::sql::value::{FromRow, Value};
use crate::sql::{connection_string, migrations};
use crate::sync_versions::{self, SyncChange, SyncSignal};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbProvider {
    MariaDb,
    Sqlite,
}

impl DbProvider {
    /// Fournisseur nomme par la configuration ; absent : MariaDB.
    pub fn parse(value: Option<&str>) -> Result<Self, DbError> {
        match value.unwrap_or_default().trim().to_lowercase().as_str() {
            "" | "mariadb" | "mysql" => Ok(DbProvider::MariaDb),
            "sqlite" => Ok(DbProvider::Sqlite),
            _ => Err(DbError::Config(format!(
                "Fournisseur de base inconnu : {}",
                value.unwrap_or_default()
            ))),
        }
    }
}

/// Une base et sa reserve de connexions : ce que le C# passe partout sous la forme `Func<RadioDbContext>`. Se clone sans cout.
#[derive(Clone)]
pub struct RadioDb {
    pool: Arc<Pool>,
    provider: DbProvider,
}

impl RadioDb {
    /// Lit la chaine de connexion (celle du C#) ; aucune connexion n'est ouverte avant la premiere requete.
    pub fn open(provider: DbProvider, connection_string: &str) -> Result<Self, DbError> {
        let settings = connection_string::parse(provider, connection_string)?;
        Ok(Self {
            pool: Arc::new(Pool::new(settings, None)),
            provider,
        })
    }

    /// Base en lecture seule (processus de secours) : voir [`ReadOnlyCommandGuard`].
    pub fn read_only(provider: DbProvider, connection_string: &str, guard: ReadOnlyCommandGuard) -> Result<Self, DbError> {
        Ok(Self::open(provider, connection_string)?.guarded(guard))
    }

    /// La meme base, avec la garde de lecture seule.
    pub fn guarded(&self, guard: ReadOnlyCommandGuard) -> Self {
        Self {
            pool: Arc::new(Pool::new(self.pool.settings.clone(), Some(Arc::new(guard)))),
            provider: self.provider,
        }
    }

    pub fn context(&self) -> RadioDbContext {
        RadioDbContext {
            db: self.clone(),
            transaction: None,
        }
    }

    pub fn provider(&self) -> DbProvider {
        self.provider
    }

    pub fn is_mysql(&self) -> bool {
        self.provider == DbProvider::MariaDb
    }

    /// Cree ou complete le schema : migrations sur MariaDB, creation directe sur SQLite. Voir [`crate::migrations`].
    pub async fn initialize_schema(&self) -> Result<(), DbError> {
        migrations::initialize_schema(self).await
    }

    /// Ferme les connexions inactives.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    pub(crate) fn pool(&self) -> &Arc<Pool> {
        &self.pool
    }

    pub(crate) fn is_guarded(&self) -> bool {
        self.pool.guard.is_some()
    }
}

struct Transaction {
    session: Pooled,
    /// Versions de synchronisation a incrementer juste avant la validation.
    changes: BTreeSet<SyncChange>,
}

/// Unite de travail sur la base : requetes, enregistrements, transactions.
///
/// Rien n'est suivi en dehors des lignes lues par `tracked_*`. Hors transaction, chaque operation emprunte une connexion et la rend, et une panne
/// passagere de MariaDB est retentee ; dans une transaction, c'est elle tout entiere qui l'est ([`transaction!`](crate::transaction!)).
pub struct RadioDbContext {
    db: RadioDb,
    transaction: Option<Transaction>,
}

/// Erreur que peut rendre le travail d'une transaction : la strategie de reprise doit y reconnaitre celle de la base.
pub trait TransactionError: From<DbError> {
    fn db_error(&self) -> Option<&DbError>;
}

impl TransactionError for DbError {
    fn db_error(&self) -> Option<&DbError> {
        Some(self)
    }
}

/// Repete une operation hors transaction sur une panne passagere.
macro_rules! with_session {
    ($ctx:expr, |$session:ident| $operation:expr) => {{
        if let Some(transaction) = &mut $ctx.transaction {
            let $session = &mut *transaction.session;
            $operation
        } else {
            let mut retry = Retry::new($ctx.db.provider);
            loop {
                let result = match $ctx.db.pool.acquire().await {
                    Ok(mut pooled) => {
                        let $session = &mut *pooled;
                        $operation
                    }
                    Err(error) => Err(error),
                };
                if !retry.wait(result.as_ref().err()).await {
                    break result;
                }
            }
        }
    }};
}

impl RadioDbContext {
    pub fn db(&self) -> &RadioDb {
        &self.db
    }

    pub fn is_mysql(&self) -> bool {
        self.db.is_mysql()
    }

    // -------------------------------------------------------------- lectures et requetes d'ensemble

    /// Requete sur la table d'une entite.
    pub fn query<T: Entity>(&mut self) -> Query<'_, T> {
        Query::new(self)
    }

    /// SQL brut qui rend des lignes : une valeur ou un n-uplet par ligne.
    pub async fn rows<R: FromRow>(&mut self, sql: &str, params: &[Value]) -> Result<Vec<R>, DbError> {
        let rows = with_session!(self, |session| session.fetch(sql, params).await)?;
        rows.iter().map(R::from_row).collect()
    }

    /// SQL brut : premiere colonne de la premiere ligne.
    pub async fn scalar<R: FromRow>(&mut self, sql: &str, params: &[Value]) -> Result<Option<R>, DbError> {
        Ok(self.rows(sql, params).await?.into_iter().next())
    }

    /// SQL brut qui rend des lignes entieres d'une entite : ``load_sql::<LogEntryRow>("SELECT {*} FROM `LogEntries` WHERE … LOCK IN SHARE MODE", …)``,
    /// ou `{*}` devient la liste des colonnes.
    pub async fn load_sql<T: Entity>(&mut self, sql: &str, params: &[Value]) -> Result<Vec<T>, DbError> {
        self.load(&sql.replacen("{*}", &query::column_list::<T>(), 1), params, false).await
    }

    pub(crate) async fn load<T: Entity>(&mut self, sql: &str, params: &[Value], include: bool) -> Result<Vec<T>, DbError> {
        with_session!(self, |session| query::load(session, sql, params, include).await)
    }

    /// SQL brut qui modifie des lignes ; rend leur nombre (lignes trouvees pour un UPDATE).
    pub async fn execute(&mut self, sql: &str, params: &[Value]) -> Result<u64, DbError> {
        with_session!(self, |session| session.execute(sql, params).await)
    }

    // -------------------------------------------------------------- enregistrements

    /// Prepare un enregistrement de plusieurs lignes, tout ou rien, dans l'ordre donne :
    ///
    /// ```
    /// # use radio_server_data::*;
    /// # async fn remplacer(ctx: &mut RadioDbContext, old: &[ClockSlot], new: &mut [ClockSlot], clock: &mut Tracked<Clock>) -> Result<(), DbError> {
    /// let mut save = ctx.save();
    /// save.remove_range(old).add_range(new).update(clock);
    /// save.commit().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn save(&mut self) -> SaveChanges<'_> {
        SaveChanges::new(self)
    }

    /// Ajoute une ligne et ses lignes filles ; la cle attribuee par la base est remplie.
    pub async fn add<T: Entity>(&mut self, row: &mut T) -> Result<(), DbError> {
        self.add_range(std::slice::from_mut(row)).await
    }

    pub async fn add_range<T: Entity>(&mut self, rows: &mut [T]) -> Result<(), DbError> {
        let mut save = SaveChanges::new(self);
        save.add_range(rows);
        save.commit().await.map(|_| ())
    }

    /// Ecrit les colonnes modifiees d'une ligne suivie. [`DbError::Concurrency`] si elle a disparu ou si son jeton de concurrence a change.
    pub async fn update<T: Entity>(&mut self, row: &mut Tracked<T>) -> Result<(), DbError> {
        let mut save = SaveChanges::new(self);
        save.update(row);
        save.commit().await.map(|_| ())
    }

    /// Supprime une ligne telle qu'elle a ete lue ([`Tracked::original`] si elle a change depuis).
    pub async fn remove<T: Entity>(&mut self, row: &T) -> Result<(), DbError> {
        let mut save = SaveChanges::new(self);
        save.remove(row);
        save.commit().await.map(|_| ())
    }

    pub(crate) async fn apply(&mut self, ops: &mut Ops<'_, '_>) -> Result<u64, DbError> {
        if self.db.is_guarded() {
            return Err(DbError::ReadOnly("SaveChanges".into()));
        }
        // Une seule instruction est deja tout ou rien.
        let several = ops.statements() > 1;
        let result = if let Some(transaction) = &mut self.transaction {
            let session = &mut *transaction.session;
            if several {
                session.raw("SAVEPOINT enregistrement").await?;
            }
            let result = ops.apply(session).await;
            if several {
                let end = if result.is_ok() {
                    "RELEASE SAVEPOINT enregistrement"
                } else {
                    "ROLLBACK TO SAVEPOINT enregistrement"
                };
                // Apres un interblocage, la transaction entiere est deja annulee et son point de reprise aussi : seule la premiere erreur compte.
                let ended = session.raw(end).await;
                if result.is_ok() {
                    ended?;
                }
            }
            result
        } else {
            with_session!(self, |session| {
                async {
                    if several {
                        session.begin().await?;
                    }
                    let result = ops.apply(session).await;
                    if several {
                        if result.is_ok() {
                            session.commit().await?;
                        } else {
                            session.rollback().await;
                        }
                    }
                    result
                }
                .await
            })
        };
        let (written, log) = result?;
        ops.accept();
        sync_versions::saved(self, log).await;
        Ok(written)
    }

    // -------------------------------------------------------------- transactions

    pub fn in_transaction(&self) -> bool {
        self.transaction.is_some()
    }

    /// Debut d'un essai de [`transaction!`](crate::transaction!) ; `None` : le travail se joint a la transaction deja ouverte.
    #[doc(hidden)]
    pub fn attempts(&self) -> Option<Retry> {
        (!self.in_transaction()).then(|| Retry::new(self.db.provider))
    }

    /// Fin d'un essai de [`transaction!`](crate::transaction!) : valide ou annule, puis rend le resultat, ou `None` s'il faut recommencer.
    #[doc(hidden)]
    pub async fn end_attempt<R, E: TransactionError>(
        &mut self,
        attempts: &mut Option<Retry>,
        result: Result<R, E>,
    ) -> Option<Result<R, E>> {
        let Some(retry) = attempts else { return Some(result) };
        let result = match result {
            Ok(value) if self.in_transaction() => self.commit().await.map(|()| value).map_err(E::from),
            result => result,
        };
        self.rollback().await;
        if retry.wait(result.as_ref().err().and_then(TransactionError::db_error)).await {
            None
        } else {
            Some(result)
        }
    }

    /// Ouvre une transaction a la main ; [`transaction!`](crate::transaction!) est preferable, elle suit la strategie de reprise. Un contexte libere sans
    /// validation annule.
    pub async fn begin_transaction(&mut self) -> Result<(), DbError> {
        if self.in_transaction() {
            return Err(DbError::InvalidOperation("Une transaction est deja ouverte sur ce contexte".into()));
        }
        let mut session = self.db.pool.acquire().await?;
        session.begin().await?;
        self.transaction = Some(Transaction {
            session,
            changes: BTreeSet::new(),
        });
        Ok(())
    }

    /// Valide : les versions de synchronisation s'incrementent dans la transaction, le signal part apres.
    pub async fn commit(&mut self) -> Result<(), DbError> {
        let Some(mut transaction) = self.transaction.take() else {
            return Err(DbError::InvalidOperation("Aucune transaction ouverte sur ce contexte".into()));
        };
        let validated = match sync_versions::bump_in_transaction(&mut transaction.session, &transaction.changes).await {
            Ok(()) => transaction.session.commit().await,
            Err(error) => Err(error),
        };
        match validated {
            Ok(()) => {
                SyncSignal::raise(&transaction.changes);
                Ok(())
            }
            Err(error) => {
                transaction.session.rollback().await;
                Err(error)
            }
        }
    }

    /// Annule la transaction ouverte ; sans effet s'il n'y en a pas.
    pub async fn rollback(&mut self) {
        if let Some(mut transaction) = self.transaction.take() {
            transaction.session.rollback().await;
        }
    }

    pub(crate) fn pending_changes(&mut self) -> Option<&mut BTreeSet<SyncChange>> {
        self.transaction.as_mut().map(|t| &mut t.changes)
    }
}

/// Execute un bloc dans une transaction, validee s'il rend `Ok`, annulee s'il rend `Err`, et **reprise depuis le debut** sur une panne passagere de
/// MariaDB (la strategie d'execution d'EF) : le bloc doit donc relire ce dont il a besoin et ne rien changer hors de la base. Dans une transaction
/// deja ouverte, il s'y joint.
///
/// `return` et `?` y quittent le bloc, pas la fonction. Le bloc peut aussi annuler lui-meme ([`RadioDbContext::rollback`]) et rendre un resultat :
/// c'est le `return` avant `CommitAsync` du C#. L'erreur est [`DbError`] ou tout type qui implemente [`TransactionError`].
///
/// C'est une macro et non une methode qui prend une fermeture : une fermeture asynchrone qui emprunte ses variables rend un futur que le compilateur ne
/// sait pas dire `Send`, donc inutilisable dans une route HTTP ou une tache.
///
/// ```
/// # use radio_server_data::*;
/// # async fn deplacer(ctx: &mut RadioDbContext, id: i64) -> Result<bool, DbError> {
/// let moved = transaction!(ctx, {
///     let Some(mut hour) = ctx.query::<LogHourRow>().filter("`Id` = ?", params![id]).tracked_first().await? else { return Ok(false) };
///     hour.version += 1;
///     ctx.update(&mut hour).await?;
///     Ok::<_, DbError>(true)
/// })?;
/// # Ok(moved)
/// # }
/// ```
#[macro_export]
macro_rules! transaction {
    ($ctx:ident, $work:block) => {{
        let mut attempts = $ctx.attempts();
        loop {
            let begun = if attempts.is_some() {
                $ctx.begin_transaction().await
            } else {
                Ok(())
            };
            let result = match begun {
                Ok(()) => async { $work }.await,
                Err(error) => Err(::core::convert::From::from(error)),
            };
            if let Some(result) = $ctx.end_attempt(&mut attempts, result).await {
                break result;
            }
        }
    }};
}

// ------------------------------------------------------------------ utilitaires

/// SHA-256 du chemin normalise, en hexadecimal : la cle d'unicite d'un fichier dans sa station.
pub fn hash_path(path: &str) -> String {
    let mut normalized = path.replace('\\', "/").trim().to_owned();
    if cfg!(windows) {
        normalized = normalized.to_lowercase();
    }
    hex(&Sha256::digest(normalized))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// Texte de recherche : minuscules, sans accents, espaces simples, 768 caracteres au plus.
pub fn normalize_search_text(parts: &[Option<&str>]) -> String {
    let mut words = String::new();
    for part in parts.iter().flatten() {
        for c in part.nfd() {
            // Le C# regarde les unites UTF-16 une a une : un caractere hors du plan de base (emoji, alphabets rares) y compte pour deux signes.
            let category = c.general_category();
            if c.len_utf16() > 1 {
                words.push(' ');
            } else if category == GeneralCategory::NonspacingMark {
                continue;
            } else if c.general_category_group() == GeneralCategoryGroup::Letter || category == GeneralCategory::DecimalNumber {
                words.push(lower(c));
            } else {
                words.push(' ');
            }
        }
        words.push(' ');
    }
    let joined = words.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    text::truncate(&joined, 768).to_owned()
}

/// Minuscule d'un caractere seul (`char.ToLowerInvariant`) : inchange quand la minuscule en demande plusieurs.
fn lower(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}
