//! Garde des contextes du processus de secours (ADR-0051), qui ne doit jamais rien ecrire : ni verrou d'antenne, ni as-run, ni incident, ni version
//! de synchronisation, ni scan. Toute commande qui n'est pas une lecture est refusee avant d'atteindre la base (MariaDB comme SQLite), ce qui
//! comprend les enregistrements, les `update` et `delete` de requete, le SQL brut et les lectures qui posent des verrous (`SELECT … FOR UPDATE`).

use std::sync::Arc;

use radio_contracts::text;

use crate::db_errors::DbError;

type Observer = Arc<dyn Fn(&str) + Send + Sync>;

/// Garde posee sur toutes les commandes d'une base ouverte par [`RadioDb::read_only`](crate::RadioDb::read_only).
#[derive(Clone, Default)]
pub struct ReadOnlyCommandGuard {
    observer: Option<Observer>,
}

impl ReadOnlyCommandGuard {
    /// Voit chaque commande avant son execution, permise ou non (tests).
    pub fn with_observer(observer: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self {
            observer: Some(Arc::new(observer)),
        }
    }

    /// Vrai si le texte n'est fait que de lectures (SELECT, SHOW, PRAGMA de lecture de schema), sans verrou.
    pub fn is_read_only(sql: &str) -> bool {
        sql.split(';').all(|raw| {
            let statement = strip_comments(raw).to_ascii_uppercase();
            if statement.is_empty() {
                return true;
            }
            let read = statement.starts_with("SELECT")
                || statement.starts_with("SHOW")
                || (statement.starts_with("PRAGMA") && !statement.contains('='));
            read && !["FOR UPDATE", "LOCK IN SHARE MODE", "INTO OUTFILE"]
                .iter()
                .any(|lock| statement.contains(lock))
        })
    }

    pub(crate) fn check(&self, sql: &str) -> Result<(), DbError> {
        if let Some(observer) = &self.observer {
            observer(sql);
        }
        if Self::is_read_only(sql) {
            return Ok(());
        }
        Err(DbError::ReadOnly(if text::len(sql) > 80 {
            format!("{}…", text::truncate(sql, 80))
        } else {
            sql.to_owned()
        }))
    }
}

fn strip_comments(statement: &str) -> &str {
    let mut s = statement.trim();
    loop {
        s = s.trim_start();
        let (open, close) = match s {
            _ if s.starts_with("--") => ("--", "\n"),
            _ if s.starts_with("/*") => ("/*", "*/"),
            _ => return s,
        };
        // La fin se cherche depuis le debut du texte, comme en C# : « /*/ » ferme son commentaire.
        let from = if open == "/*" { 1 } else { 0 };
        match s[from..].find(close) {
            Some(end) => s = &s[from + end + close.len()..],
            None => return "",
        }
    }
}
