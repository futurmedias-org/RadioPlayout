//! Chaines de connexion de MySqlConnector et de Microsoft.Data.Sqlite : celles des installations existantes s'emploient telles quelles.

use std::collections::BTreeMap;
use std::time::Duration;

use sqlx::mysql::{MySqlConnectOptions, MySqlSslMode};
use sqlx::sqlite::SqliteConnectOptions;

use crate::db_errors::DbError;
use crate::radio_db_context::DbProvider;

/// Delai d'une commande : `CommandTimeout(60)` du C# pour MariaDB.
const MARIADB_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

/// Mots-cles de MySqlConnector sans effet ici : acceptes pour ne pas refuser une chaine valable.
const MYSQL_IGNORED: &[&str] = &[
    "allowloadlocalinfile",
    "allowpublickeyretrieval",
    "allowuservariables",
    "allowzerodatetime",
    "applicationname",
    "autoenlist",
    "cancellationtimeout",
    "certificatefile",
    "certificatepassword",
    "certificatestorelocation",
    "certificatethumbprint",
    "characterset",
    "charset",
    "commandtimeout",
    "connectionidleping",
    "connectionidlepingtime",
    "connectionidletimeout",
    "connectionlifetime",
    "connectionprotocol",
    "connectionreset",
    "convertzerodatetime",
    "datetimekind",
    "defaultcommandtimeout",
    "deferconnectionreset",
    "dnscheckinterval",
    "forcesynchronous",
    "guidformat",
    "ignorecommandtransaction",
    "ignoreprepare",
    "interactivesession",
    "keepalive",
    "loadbalance",
    "minimumpoolsize",
    "minpoolsize",
    "nobackslashescapes",
    "oldguids",
    "persistsecurityinfo",
    "pipelining",
    "pipename",
    "pooling",
    "protocol",
    "serverredirectionmode",
    "serverrsapublickeyfile",
    "serverspn",
    "tlsciphersuites",
    "tlsversion",
    "treattinyasboolean",
    "useaffectedrows",
    "usecompression",
    "usexatransactions",
];

/// Ce qu'il faut pour ouvrir une connexion.
#[derive(Clone)]
pub(crate) struct ConnectSettings {
    pub backend: BackendSettings,
    pub max_pool_size: usize,
    pub connect_timeout: Duration,
    pub command_timeout: Duration,
}

#[derive(Clone)]
pub(crate) enum BackendSettings {
    MySql {
        options: Box<MySqlConnectOptions>,
        database: String,
    },
    Sqlite {
        options: Box<SqliteConnectOptions>,
    },
}

pub(crate) fn parse(provider: DbProvider, text: &str) -> Result<ConnectSettings, DbError> {
    match provider {
        DbProvider::MariaDb => mysql(split(text)?),
        DbProvider::Sqlite => sqlite(split(text)?),
    }
}

/// Paires « cle=valeur » d'une chaine de connexion ADO.NET : valeurs entre guillemets simples ou doubles (doubles a l'interieur), derniere paire
/// gagnante, cles sans casse ni espaces.
fn split(text: &str) -> Result<BTreeMap<String, String>, DbError> {
    let invalid = || DbError::Config("Chaine de connexion incorrecte".into());
    let mut result = BTreeMap::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars.next_if(|c| *c == ';' || c.is_whitespace()).is_some() {}
        if chars.peek().is_none() {
            return Ok(result);
        }
        let mut key = String::new();
        loop {
            match chars.next() {
                Some('=') if chars.peek() == Some(&'=') => {
                    chars.next();
                    key.push('=');
                }
                Some('=') => break,
                Some(c) => key.push(c),
                None => return Err(invalid()),
            }
        }
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let mut value = String::new();
        if let Some(quote) = chars.next_if(|c| *c == '"' || *c == '\'') {
            loop {
                match chars.next() {
                    Some(c) if c == quote && chars.next_if_eq(&quote).is_some() => value.push(quote),
                    Some(c) if c == quote => break,
                    Some(c) => value.push(c),
                    None => return Err(invalid()),
                }
            }
            while chars.next_if(|c| c.is_whitespace()).is_some() {}
            if !matches!(chars.next(), None | Some(';')) {
                return Err(invalid());
            }
        } else {
            while let Some(c) = chars.next_if(|c| *c != ';') {
                value.push(c);
            }
            value.truncate(value.trim_end().len());
        }
        let key: String = key
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .flat_map(char::to_lowercase)
            .collect();
        if key.is_empty() {
            return Err(invalid());
        }
        result.insert(key, value);
    }
}

fn number(key: &str, value: &str) -> Result<u64, DbError> {
    value
        .trim()
        .parse()
        .map_err(|_| DbError::Config(format!("Valeur incorrecte dans la chaine de connexion : {key}")))
}

fn flag(key: &str, value: &str) -> Result<bool, DbError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "1" => Ok(true),
        "false" | "no" | "0" => Ok(false),
        _ => Err(DbError::Config(format!("Valeur incorrecte dans la chaine de connexion : {key}"))),
    }
}

fn unknown(key: &str) -> DbError {
    DbError::Config(format!("Mot-cle inconnu dans la chaine de connexion : {key}"))
}

fn mysql(pairs: BTreeMap<String, String>) -> Result<ConnectSettings, DbError> {
    // Les memes reglages de session que MySqlConnector : utf8mb4, fuseau et sql_mode du serveur ; « lignes trouvees » pour un UPDATE sans changement.
    let mut options = MySqlConnectOptions::new()
        .charset("utf8mb4")
        .timezone(None::<String>)
        .set_names(true)
        .pipes_as_concat(false)
        .no_engine_substitution(false);
    let mut database = String::new();
    let mut max_pool_size = 100;
    let mut connect_timeout = 15;
    for (key, value) in &pairs {
        options = match key.as_str() {
            "server" | "host" | "datasource" | "address" | "addr" | "networkaddress" => {
                if value.starts_with('/') {
                    options.socket(value)
                } else {
                    options.host(value)
                }
            }
            "port" => options.port(u16::try_from(number(key, value)?).map_err(|_| DbError::Config("Port incorrect".into()))?),
            "database" | "initialcatalog" => {
                database.clone_from(value);
                options
            }
            "userid" | "username" | "uid" | "user" => options.username(value),
            "password" | "pwd" => options.password(value),
            "sslmode" => options.ssl_mode(match value.trim().to_ascii_lowercase().as_str() {
                "none" | "disabled" => MySqlSslMode::Disabled,
                "preferred" => MySqlSslMode::Preferred,
                "required" => MySqlSslMode::Required,
                "verifyca" => MySqlSslMode::VerifyCa,
                "verifyfull" => MySqlSslMode::VerifyIdentity,
                _ => return Err(DbError::Config(format!("Valeur incorrecte dans la chaine de connexion : {key}"))),
            }),
            "sslca" | "cacertificatefile" => options.ssl_ca(value),
            "sslcert" => options.ssl_client_cert(value),
            "sslkey" => options.ssl_client_key(value),
            "maximumpoolsize" | "maxpoolsize" => {
                max_pool_size = number(key, value)?.clamp(1, 10_000) as usize;
                options
            }
            "connectiontimeout" | "connecttimeout" => {
                connect_timeout = number(key, value)?;
                options
            }
            k if MYSQL_IGNORED.contains(&k) => options,
            k => return Err(unknown(k)),
        };
    }
    Ok(ConnectSettings {
        backend: BackendSettings::MySql {
            options: Box::new(options),
            database,
        },
        max_pool_size,
        connect_timeout: Duration::from_secs(if connect_timeout == 0 { 3600 } else { connect_timeout }),
        command_timeout: MARIADB_COMMAND_TIMEOUT,
    })
}

fn sqlite(pairs: BTreeMap<String, String>) -> Result<ConnectSettings, DbError> {
    let mut options = SqliteConnectOptions::new().create_if_missing(true).foreign_keys(true);
    let mut timeout = 30;
    for (key, value) in &pairs {
        options = match key.as_str() {
            "datasource" | "filename" => {
                if value == ":memory:" {
                    options.in_memory(true)
                } else {
                    options.filename(value)
                }
            }
            "mode" => match value.trim().to_ascii_lowercase().as_str() {
                "readwritecreate" => options,
                "readwrite" => options.create_if_missing(false),
                "readonly" => options.create_if_missing(false).read_only(true),
                "memory" => options.in_memory(true),
                _ => return Err(DbError::Config(format!("Valeur incorrecte dans la chaine de connexion : {key}"))),
            },
            "cache" => options.shared_cache(value.trim().eq_ignore_ascii_case("shared")),
            "foreignkeys" => options.foreign_keys(value.is_empty() || flag(key, value)?),
            "defaulttimeout" | "commandtimeout" => {
                timeout = number(key, value)?;
                options
            }
            "pooling" | "recursivetriggers" | "vfs" => options,
            "password" if value.is_empty() => options,
            "password" => return Err(DbError::Config("Base SQLite chiffree : non geree".into())),
            k => return Err(unknown(k)),
        };
    }
    // Voir sqlite_connection_setup : attente du verrou et journal WAL a chaque ouverture.
    let options = crate::sqlite_connection_setup::apply(options, timeout);
    Ok(ConnectSettings {
        backend: BackendSettings::Sqlite {
            options: Box::new(options),
        },
        max_pool_size: 100,
        connect_timeout: Duration::from_secs(60),
        // SQLite repond de lui-meme quand l'attente du verrou est finie.
        command_timeout: Duration::from_secs(if timeout == 0 { 24 * 3600 } else { timeout.max(30) * 20 }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_follow_the_ado_net_rules() {
        let p =
            split("Server = db ;Port=3306;User Id=radio;Password=\"a;b\"\"c=d\";CharSet=utf8mb4;; pwd='it''s' ;Database= x y ").unwrap();
        assert_eq!(p["server"], "db");
        assert_eq!(p["userid"], "radio");
        assert_eq!(p["password"], "a;b\"c=d");
        assert_eq!(p["pwd"], "it's");
        assert_eq!(p["database"], "x y");
        assert!(split("Server").is_err());
        assert!(split("Password=\"abc").is_err());
    }

    #[test]
    fn an_unknown_keyword_is_refused_and_a_known_one_ignored() {
        assert!(parse(DbProvider::MariaDb, "Server=db;TreatTinyAsBoolean=true;Keep Alive=3").is_ok());
        assert!(parse(DbProvider::MariaDb, "Server=db;Serveur=db").is_err());
        assert!(parse(DbProvider::Sqlite, "Data Source=x.db;Default Timeout=5").is_ok());
        assert!(parse(DbProvider::Sqlite, "Data Source=x.db;Port=5").is_err());
    }

    #[test]
    fn mysql_options_are_read() {
        let s = parse(
            DbProvider::MariaDb,
            "Server=db;Port=3310;Database=radio;User=u;Password=p;Max Pool Size=7;Connect Timeout=4",
        )
        .unwrap();
        assert_eq!((s.max_pool_size, s.connect_timeout.as_secs()), (7, 4));
        let BackendSettings::MySql { options, database } = s.backend else {
            panic!()
        };
        assert_eq!(
            (options.get_host(), options.get_port(), options.get_username(), database.as_str()),
            ("db", 3310, "u", "radio")
        );
    }
}
