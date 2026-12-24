//! Enregistrement de lignes (le `SaveChanges` d'EF, sans suivi automatique) : les lignes a ajouter, modifier et supprimer sont donnees, dans l'ordre.

use super::BoxFuture;
use super::connection::Session;
use super::entity::{Change, Entity, Tracked};
use super::value::Value;
use crate::db_errors::DbError;
use crate::radio_db_context::RadioDbContext;

/// Lignes d'un meme INSERT, au plus.
const MAX_ROWS: usize = 500;
/// Taille approchee d'un INSERT, au plus (`max_allowed_packet` vaut 16 Mio par defaut).
const MAX_BYTES: usize = 4 << 20;

/// D'ou vient la station d'une ligne enregistree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Owner {
    Station(i32),
    Clock(i32),
    Template(i32),
    Campaign(i32),
    Category(i32),
    Folder(i32),
    /// Code de station d'un reglage « prefixe:CODE ».
    Code(String),
}

/// Ce qu'un enregistrement a touche, pour les versions de synchronisation.
#[derive(Default)]
pub struct SaveLog {
    pub(crate) notes: Vec<(Owner, &'static str)>,
    /// Stations des parents vus dans le meme enregistrement : une horloge ajoutee avec ses creneaux, une categorie supprimee avec sa regle.
    pub(crate) owners: Vec<(Owner, i32)>,
}

trait SaveOp: Send {
    /// Nombre d'instructions SQL prevues.
    fn statements(&self) -> usize;
    fn apply<'s>(&'s mut self, session: &'s mut Session, log: &'s mut SaveLog) -> BoxFuture<'s, Result<u64, DbError>>;
    /// L'enregistrement est acquis : les cles attribuees et les valeurs d'origine passent dans les lignes de l'appelant.
    fn accept(&mut self);
}

/// Lignes a enregistrer ensemble : tout ou rien. Voir [`RadioDbContext::save`].
#[must_use = "rien n'est ecrit avant `commit`"]
pub struct SaveChanges<'a> {
    context: &'a mut RadioDbContext,
    ops: Vec<Box<dyn SaveOp + 'a>>,
}

impl<'a> SaveChanges<'a> {
    pub(crate) fn new(context: &'a mut RadioDbContext) -> Self {
        Self { context, ops: Vec::new() }
    }

    /// Ajoute une ligne, avec ses lignes filles. Sa cle est remplie a la reussite.
    pub fn add<T: Entity>(&mut self, row: &'a mut T) -> &mut Self {
        self.add_range(std::slice::from_mut(row))
    }

    pub fn add_range<T: Entity>(&mut self, rows: &'a mut [T]) -> &mut Self {
        self.ops.push(Box::new(Add { rows, saved: Vec::new() }));
        self
    }

    /// Ecrit les colonnes modifiees d'une ligne suivie ; rien si aucune ne l'est. Ses lignes filles ne sont pas regardees.
    pub fn update<T: Entity>(&mut self, row: &'a mut Tracked<T>) -> &mut Self {
        self.ops.push(Box::new(Update { row }));
        self
    }

    pub fn update_range<T: Entity>(&mut self, rows: &'a mut [Tracked<T>]) -> &mut Self {
        for row in rows {
            self.update(row);
        }
        self
    }

    /// Supprime une ligne telle qu'elle a ete lue ([`Tracked::original`] si elle a change depuis). Une ligne deja partie est une erreur ([`DbError::Concurrency`]).
    pub fn remove<T: Entity>(&mut self, row: &'a T) -> &mut Self {
        self.remove_range(std::slice::from_ref(row))
    }

    pub fn remove_range<T: Entity>(&mut self, rows: &'a [T]) -> &mut Self {
        self.ops.push(Box::new(Remove { rows }));
        self
    }

    /// Enregistre et rend le nombre de lignes ecrites. En cas d'echec, rien n'est ecrit et les lignes de l'appelant gardent leur etat.
    pub async fn commit(self) -> Result<u64, DbError> {
        let Self { context, mut ops } = self;
        context.apply(&mut Ops(&mut ops)).await
    }
}

/// Les operations d'un enregistrement, vues du contexte.
pub(crate) struct Ops<'o, 'a>(&'o mut Vec<Box<dyn SaveOp + 'a>>);

impl Ops<'_, '_> {
    pub(crate) fn statements(&self) -> usize {
        self.0.iter().map(|op| op.statements()).sum()
    }

    pub(crate) async fn apply(&mut self, session: &mut Session) -> Result<(u64, SaveLog), DbError> {
        let mut log = SaveLog::default();
        let mut written = 0;
        for op in self.0.iter_mut() {
            written += op.apply(session, &mut log).await.map_err(DbError::into_update)?;
        }
        Ok((written, log))
    }

    pub(crate) fn accept(&mut self) {
        self.0.iter_mut().for_each(|op| op.accept());
    }
}

struct Add<'a, T> {
    rows: &'a mut [T],
    /// Copie travaillee : une reprise repart des lignes de l'appelant.
    saved: Vec<T>,
}

impl<T: Entity> SaveOp for Add<'_, T> {
    fn statements(&self) -> usize {
        self.rows.len() + self.rows.iter().map(Entity::child_count).sum::<usize>()
    }

    fn apply<'s>(&'s mut self, session: &'s mut Session, log: &'s mut SaveLog) -> BoxFuture<'s, Result<u64, DbError>> {
        Box::pin(async move {
            self.saved = self.rows.to_vec();
            insert_rows(session, &mut self.saved, log).await?;
            Ok(self.statements() as u64)
        })
    }

    fn accept(&mut self) {
        for (row, saved) in self.rows.iter_mut().zip(self.saved.drain(..)) {
            *row = saved;
        }
    }
}

struct Update<'a, T> {
    row: &'a mut Tracked<T>,
}

impl<T: Entity> SaveOp for Update<'_, T> {
    fn statements(&self) -> usize {
        usize::from(!self.row.modified().is_empty())
    }

    fn apply<'s>(&'s mut self, session: &'s mut Session, log: &'s mut SaveLog) -> BoxFuture<'s, Result<u64, DbError>> {
        Box::pin(async move {
            let columns = self.row.modified();
            if columns.is_empty() {
                T::note_owner(self.row, log);
                return Ok(0);
            }
            let after: &T = self.row;
            let values = after.values();
            let mut params: Vec<Value> = Vec::with_capacity(columns.len() + T::KEY.len() + 1);
            let mut sets = Vec::with_capacity(columns.len());
            for (column, value) in T::columns().iter().zip(values).filter(|(c, _)| columns.contains(c)) {
                sets.push(format!("`{column}` = ?"));
                params.push(value);
            }
            let sql = format!(
                "UPDATE `{}` SET {} WHERE {}",
                T::TABLE,
                sets.join(", "),
                key_filter(self.row.original(), &mut params)
            );
            if session.execute(&sql, &params).await? != 1 {
                return Err(DbError::Concurrency);
            }
            T::note_owner(after, log);
            T::note(
                Change::Modified {
                    before: self.row.original(),
                    after,
                    columns: &columns,
                },
                log,
            );
            Ok(1)
        })
    }

    fn accept(&mut self) {
        self.row.accept();
    }
}

struct Remove<'a, T> {
    rows: &'a [T],
}

impl<T: Entity> SaveOp for Remove<'_, T> {
    fn statements(&self) -> usize {
        self.rows.len()
    }

    fn apply<'s>(&'s mut self, session: &'s mut Session, log: &'s mut SaveLog) -> BoxFuture<'s, Result<u64, DbError>> {
        Box::pin(async move {
            for row in self.rows {
                let mut params = Vec::new();
                let sql = format!("DELETE FROM `{}` WHERE {}", T::TABLE, key_filter(row, &mut params));
                if session.execute(&sql, &params).await? != 1 {
                    return Err(DbError::Concurrency);
                }
                T::note_owner(row, log);
                T::note(Change::Deleted(row), log);
            }
            Ok(self.rows.len() as u64)
        })
    }

    fn accept(&mut self) {}
}

/// Cle et jeton de concurrence d'une ligne telle qu'elle a ete lue.
fn key_filter<T: Entity>(row: &T, params: &mut Vec<Value>) -> String {
    let values = row.values();
    let parts: Vec<String> = T::KEY
        .iter()
        .chain(&T::CONCURRENCY)
        .map(|column| {
            let index = T::columns().iter().position(|c| c == column).expect("colonne de cle inconnue");
            params.push(values[index].clone());
            format!("`{column}` = ?")
        })
        .collect();
    parts.join(" AND ")
}

/// Insere des lignes, puis leurs lignes filles ; les cles attribuees par la base sont relues.
pub(crate) async fn insert_rows<T: Entity>(session: &mut Session, rows: &mut [T], log: &mut SaveLog) -> Result<(), DbError> {
    let columns = T::columns();
    let max_rows = if session.is_mysql() {
        MAX_ROWS.min(60_000 / columns.len())
    } else {
        1
    };
    let mut start = 0;
    while start < rows.len() {
        // Un meme INSERT ne porte que des lignes a cle donnee, ou que des lignes a cle attribuee.
        let generated = T::AUTO && rows[start].auto_id() == 0;
        let listed = |column: &&str| !(generated && T::KEY.contains(column));
        let (mut params, mut bytes, mut end) = (Vec::new(), 0, start);
        while end < rows.len() && end - start < max_rows && bytes < MAX_BYTES && (T::AUTO && rows[end].auto_id() == 0) == generated {
            for (_, value) in columns.iter().zip(rows[end].values()).filter(|(c, _)| listed(c)) {
                bytes += match &value {
                    Value::Text(t) => t.len(),
                    Value::Bytes(b) => b.len(),
                    _ => 8,
                };
                params.push(value);
            }
            end += 1;
        }
        let names: Vec<String> = columns.iter().filter(|c| listed(c)).map(|c| format!("`{c}`")).collect();
        let row = format!("({})", vec!["?"; names.len()].join(", "));
        let mut sql = format!(
            "INSERT INTO `{}` ({}) VALUES {}",
            T::TABLE,
            names.join(", "),
            vec![row; end - start].join(", ")
        );
        if generated {
            sql.push_str(&format!(" RETURNING `{}`", T::KEY[0]));
            let ids = session.fetch(&sql, &params).await?;
            for (row, id) in rows[start..end].iter_mut().zip(ids) {
                row.set_auto_id(id.get(0)?);
            }
        } else {
            session.execute(&sql, &params).await?;
        }
        for row in &mut rows[start..end] {
            T::note_owner(row, log);
            T::note(Change::Added(row), log);
            if T::HAS_CHILDREN {
                row.insert_children(session, log).await?;
            }
        }
        start = end;
    }
    Ok(())
}
