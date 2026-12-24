//! Requetes sur une table : le strict necessaire de LINQ, le reste en SQL.

use std::collections::HashMap;

use super::connection::Session;
use super::entity::{Entity, Tracked};
use super::value::{FromRow, Value, list};
use crate::db_errors::DbError;
use crate::radio_db_context::RadioDbContext;

/// Requete sur la table d'une entite. Les textes SQL nomment les colonnes telles qu'en base ; tout ce qui vient de l'exterieur passe par `?` et
/// [`params!`](crate::params). Les noms s'entourent d'accents graves (`` `Key` ``) sur les deux bases, et les colonnes d'une sous-requete liee se
/// prefixent du nom de la table.
#[must_use = "une requete ne part qu'avec `to_list`, `first`, `count`…"]
pub struct Query<'c, T> {
    context: &'c mut RadioDbContext,
    filters: Vec<String>,
    params: Vec<Value>,
    order: String,
    skip: Option<i64>,
    take: Option<i64>,
    include: bool,
    entity: std::marker::PhantomData<fn() -> T>,
}

impl<'c, T: Entity> Query<'c, T> {
    pub(crate) fn new(context: &'c mut RadioDbContext) -> Self {
        let (filters, params, order) = Default::default();
        Self {
            context,
            filters,
            params,
            order,
            skip: None,
            take: None,
            include: false,
            entity: std::marker::PhantomData,
        }
    }

    /// Condition, ajoutee aux precedentes (ET).
    pub fn filter(mut self, sql: impl Into<String>, params: Vec<Value>) -> Self {
        self.filters.push(sql.into());
        self.params.extend(params);
        self
    }

    /// Condition posee seulement quand le premier argument est vrai.
    pub fn filter_if(self, condition: bool, sql: &str, params: Vec<Value>) -> Self {
        if condition { self.filter(sql, params) } else { self }
    }

    /// Tri, ajoute au precedent : ``order_by("`Position`, `Id` DESC")``.
    pub fn order_by(mut self, sql: &str) -> Self {
        if !self.order.is_empty() {
            self.order.push_str(", ");
        }
        self.order.push_str(sql);
        self
    }

    pub fn skip(mut self, rows: i64) -> Self {
        self.skip = Some(rows);
        self
    }

    pub fn take(mut self, rows: i64) -> Self {
        self.take = Some(rows);
        self
    }

    /// Charge aussi les lignes filles (`Include`) : `slots`, `entries`. Les cas d'un creneau Condition le sont toujours.
    pub fn include(mut self) -> Self {
        self.include = true;
        self
    }

    fn filter_sql(&self) -> String {
        if self.filters.is_empty() {
            String::new()
        } else {
            format!(" WHERE ({})", self.filters.join(") AND ("))
        }
    }

    fn select(&self, columns: &str) -> String {
        let mut sql = format!("SELECT {columns} FROM `{}`{}", T::TABLE, self.filter_sql());
        if !self.order.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&self.order);
        }
        if self.take.is_some() || self.skip.is_some() {
            sql.push_str(&format!(" LIMIT {}", self.take.unwrap_or(i64::MAX).max(0)));
        }
        if let Some(skip) = self.skip {
            sql.push_str(&format!(" OFFSET {}", skip.max(0)));
        }
        sql
    }

    pub async fn to_list(self) -> Result<Vec<T>, DbError> {
        let sql = self.select(&column_list::<T>());
        self.context.load(&sql, &self.params, self.include).await
    }

    /// Les memes lignes sans lire des colonnes lourdes : elles reviennent vides. Seulement pour des colonnes qui admettent NULL.
    pub async fn to_list_without(self, heavy: &[&str]) -> Result<Vec<T>, DbError> {
        let columns = T::columns().iter().map(|c| {
            if heavy.contains(c) {
                "NULL".to_owned()
            } else {
                format!("`{}`.`{c}`", T::TABLE)
            }
        });
        let sql = self.select(&columns.collect::<Vec<_>>().join(", "));
        self.context.load(&sql, &self.params, self.include).await
    }

    pub async fn first(self) -> Result<Option<T>, DbError> {
        Ok(self.take(1).to_list().await?.pop())
    }

    /// Lignes a modifier : voir [`Tracked`].
    pub async fn tracked_list(self) -> Result<Vec<Tracked<T>>, DbError> {
        Ok(self.to_list().await?.into_iter().map(Tracked::new).collect())
    }

    pub async fn tracked_first(self) -> Result<Option<Tracked<T>>, DbError> {
        Ok(self.first().await?.map(Tracked::new))
    }

    /// Quelques colonnes ou expressions (`Select`) : ``.columns::<(i32, String)>("`Id`, `Code`")``.
    pub async fn columns<R: FromRow>(self, sql: &str) -> Result<Vec<R>, DbError> {
        let sql = self.select(sql);
        self.context.rows(&sql, &self.params).await
    }

    /// Une expression de la premiere ligne.
    pub async fn column<R: FromRow>(self, sql: &str) -> Result<Option<R>, DbError> {
        Ok(self.take(1).columns(sql).await?.pop())
    }

    pub async fn count(self) -> Result<i64, DbError> {
        let sql = format!("SELECT COUNT(*) FROM `{}`{}", T::TABLE, self.filter_sql());
        Ok(self.context.rows(&sql, &self.params).await?.pop().unwrap_or(0))
    }

    pub async fn any(self) -> Result<bool, DbError> {
        Ok(self.column::<i64>("1").await?.is_some())
    }

    /// `ExecuteUpdate` : ``.update("`Status` = ?, `RowVersion` = `RowVersion` + 1", params![3])``. Rend le nombre de lignes trouvees. Les versions de
    /// synchronisation ne le voient pas : voir [`sync_versions::mark_changed`](crate::sync_versions::mark_changed).
    pub async fn update(self, set: &str, set_params: Vec<Value>) -> Result<u64, DbError> {
        let sql = format!("UPDATE `{}` SET {set}{}", T::TABLE, self.filter_sql());
        let params = [set_params, self.params].concat();
        self.context.execute(&sql, &params).await
    }

    /// `ExecuteDelete`. Meme remarque que [`Query::update`].
    pub async fn delete(self) -> Result<u64, DbError> {
        let sql = format!("DELETE FROM `{}`{}", T::TABLE, self.filter_sql());
        self.context.execute(&sql, &self.params).await
    }
}

pub(crate) fn column_list<T: Entity>() -> String {
    T::columns()
        .iter()
        .map(|c| format!("`{}`.`{c}`", T::TABLE))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Lignes d'une requete et leurs lignes filles.
pub(crate) async fn load<T: Entity>(session: &mut Session, sql: &str, params: &[Value], include: bool) -> Result<Vec<T>, DbError> {
    let rows = session.fetch(sql, params).await?;
    let mut rows = rows.iter().map(T::read).collect::<Result<Vec<T>, _>>()?;
    if T::HAS_CHILDREN && !rows.is_empty() {
        T::load_children(session, &mut rows, include).await?;
    }
    Ok(rows)
}

/// Lignes filles de plusieurs parents, par parent puis par identifiant (l'ordre d'un Include).
pub(crate) async fn children<T: Entity>(session: &mut Session, foreign_key: &str, parents: &[i64]) -> Result<Vec<T>, DbError> {
    let mut result = Vec::new();
    for chunk in parents.chunks(1000) {
        let sql = format!(
            "SELECT {} FROM `{}` WHERE `{foreign_key}` IN ? ORDER BY `{foreign_key}`, `Id`",
            column_list::<T>(),
            T::TABLE
        );
        result.extend(Box::pin(load::<T>(session, &sql, &[list(chunk)], false)).await?);
    }
    Ok(result)
}

pub(crate) fn attach<P, C>(
    parents: &mut [P],
    children: Vec<C>,
    id: impl Fn(&P) -> i64,
    foreign_key: impl Fn(&C) -> i64,
    slot: impl Fn(&mut P) -> &mut Vec<C>,
) {
    let mut by_parent: HashMap<i64, Vec<C>> = HashMap::new();
    for child in children {
        by_parent.entry(foreign_key(&child)).or_default().push(child);
    }
    for parent in parents {
        *slot(parent) = by_parent.remove(&id(parent)).unwrap_or_default();
    }
}
